use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Mutex;
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WindowEvent,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartManagerExt};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

pub const MAX_BANDS: usize = 16;
pub const SAMPLE_RATE: f64 = 48000.0;

/// Supported Equalizer APO Parametric Filter Types
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum FilterType {
    Peak,      // PK
    LowShelf,  // LSC
    HighShelf, // HSC
    HighPass,  // HPQ (supports custom Q in Equalizer APO)
    LowPass,   // LPQ (supports custom Q in Equalizer APO)
    Notch,     // NO
}

impl FilterType {
    pub fn apo_code(&self) -> &'static str {
        match self {
            FilterType::Peak => "PK",
            FilterType::LowShelf => "LSC",
            FilterType::HighShelf => "HSC",
            FilterType::HighPass => "HPQ",
            FilterType::LowPass => "LPQ",
            FilterType::Notch => "NO",
        }
    }

    pub fn uses_gain(&self) -> bool {
        matches!(
            self,
            FilterType::Peak | FilterType::LowShelf | FilterType::HighShelf
        )
    }
}

/// A single parametric EQ band
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EqBand {
    pub id: u64,
    pub enabled: bool,
    pub filter_type: FilterType,
    pub freq_hz: f64, // 20.0 ..= 20000.0
    pub gain_db: f64, // -18.0 ..= +18.0
    pub q: f64,       // 0.1 ..= 10.0
}

impl EqBand {
    pub fn clamped(&self) -> Self {
        let safe_freq = if self.freq_hz.is_finite() { self.freq_hz } else { 1000.0 };
        let safe_gain = if self.gain_db.is_finite() { self.gain_db } else { 0.0 };
        let safe_q = if self.q.is_finite() { self.q } else { 1.0 };

        Self {
            id: self.id,
            enabled: self.enabled,
            filter_type: self.filter_type,
            freq_hz: safe_freq.clamp(20.0, 20000.0),
            gain_db: safe_gain.clamp(-18.0, 18.0),
            q: safe_q.clamp(0.1, 10.0),
        }
    }

    pub fn to_apo_line(&self, index_1_based: usize) -> String {
        let b = self.clamped();
        let state_str = if b.enabled { "ON" } else { "OFF" };
        if b.filter_type.uses_gain() {
            format!(
                "Filter {}: {} {} Fc {:.1} Hz Gain {:.2} dB Q {:.2}",
                index_1_based,
                state_str,
                b.filter_type.apo_code(),
                b.freq_hz,
                b.gain_db,
                b.q
            )
        } else {
            format!(
                "Filter {}: {} {} Fc {:.1} Hz Q {:.2}",
                index_1_based,
                state_str,
                b.filter_type.apo_code(),
                b.freq_hz,
                b.q
            )
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HotkeyConfig {
    pub enabled: bool,
    pub nudge_left: String,
    pub nudge_right: String,
    pub reset_center: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            nudge_left: "Ctrl+Alt+Left".to_string(),
            nudge_right: "Ctrl+Alt+Right".to_string(),
            reset_center: "Ctrl+Alt+Down".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    pub balance_db: f64,
    pub bypass: bool,
    pub device_line: String,
    pub setup_dismissed: bool,
    pub link_channels: bool,
    /// When true, subtracts max positive EQ gain from Preamp to prevent clipping.
    pub auto_headroom: bool,
    pub bands_l: Vec<EqBand>,
    pub bands_r: Vec<EqBand>,
    /// Milestone 4: System integration settings
    pub hotkeys: HotkeyConfig,
    pub start_minimized: bool,
    pub close_to_tray: bool,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            balance_db: 0.0,
            bypass: false,
            device_line: String::new(),
            setup_dismissed: false,
            link_channels: true,
            auto_headroom: false,
            bands_l: Vec::new(),
            bands_r: Vec::new(),
            hotkeys: HotkeyConfig::default(),
            start_minimized: false,
            close_to_tray: true,
        }
    }
}

pub struct ManagedState(pub Mutex<AppState>);

#[derive(Debug, Clone, Serialize)]
pub struct HotkeyTriggeredPayload {
    pub action: String,
    pub state: AppState,
    pub apo_text: String,
}

#[derive(Debug, Serialize)]
pub struct ApoStatus {
    pub apo_installed: bool,
    pub apo_config_path: String,
    pub include_configured: bool,
    pub config_dir_writable: bool,
    pub generated_file_path: String,
    pub apo_live_file_path: String,
    pub include_line_to_copy: String,
}

/// Pure function: computes (attenuation_l_db, attenuation_r_db) from balance_db.
pub fn compute_balance_attenuation(balance_db: f64) -> (f64, f64) {
    let clamped = balance_db.clamp(-12.0, 12.0);
    if clamped > 0.0 {
        (-clamped, 0.0)
    } else if clamped < 0.0 {
        (0.0, clamped)
    } else {
        (0.0, 0.0)
    }
}

/// Pure function: computes auto-headroom attenuation (<= 0.0 dB) for a channel's band list.
pub fn compute_channel_headroom(bands: &[EqBand]) -> f64 {
    let max_pos_gain = bands
        .iter()
        .take(MAX_BANDS)
        .filter(|b| b.enabled && b.filter_type.uses_gain())
        .map(|b| b.clamped().gain_db)
        .fold(0.0_f64, f64::max);

    if max_pos_gain > 0.0 {
        -max_pos_gain
    } else {
        0.0
    }
}

/// Generates the complete Equalizer APO configuration text from `AppState`.
pub fn generate_apo_text(state: &AppState) -> String {
    let mut lines = Vec::new();
    lines.push("# Generated by BalanceEQ - do not edit".to_string());

    let trimmed_device = state.device_line.trim();
    if !trimmed_device.is_empty() {
        if trimmed_device.to_lowercase().starts_with("device:") {
            lines.push(trimmed_device.to_string());
        } else {
            lines.push(format!("Device: {}", trimmed_device));
        }
    }

    if state.bypass {
        lines.push("# Global Bypass ON".to_string());
        lines.push("Channel: all".to_string());
        lines.push("Preamp: 0.00 dB".to_string());
        return lines.join("\r\n") + "\r\n";
    }

    let (att_l, att_r) = compute_balance_attenuation(state.balance_db);
    let active_bands_l = &state.bands_l;
    let active_bands_r = if state.link_channels {
        &state.bands_l
    } else {
        &state.bands_r
    };

    let headroom_l = if state.auto_headroom {
        compute_channel_headroom(active_bands_l)
    } else {
        0.0
    };
    let headroom_r = if state.auto_headroom {
        compute_channel_headroom(active_bands_r)
    } else {
        0.0
    };

    let total_preamp_l = att_l + headroom_l;
    let total_preamp_r = att_r + headroom_r;

    lines.push("Channel: L".to_string());
    lines.push(format!("Preamp: {:.2} dB", total_preamp_l));
    for (idx, band) in active_bands_l.iter().take(MAX_BANDS).enumerate() {
        lines.push(band.to_apo_line(idx + 1));
    }

    lines.push("Channel: R".to_string());
    lines.push(format!("Preamp: {:.2} dB", total_preamp_r));
    for (idx, band) in active_bands_r.iter().take(MAX_BANDS).enumerate() {
        lines.push(band.to_apo_line(idx + 1));
    }

    lines.push("Channel: all".to_string());
    lines.join("\r\n") + "\r\n"
}

// ============================================================================
// RBJ Audio EQ Cookbook Biquad Magnitude Response Math
// ============================================================================

#[derive(Debug, Clone, Copy)]
pub struct BiquadCoeffs {
    pub b0: f64,
    pub b1: f64,
    pub b2: f64,
    pub a1: f64,
    pub a2: f64,
}

pub fn compute_biquad_coeffs(band: &EqBand, sample_rate: f64) -> BiquadCoeffs {
    let b = band.clamped();
    let w0 = 2.0 * PI * b.freq_hz / sample_rate;
    let cos_w0 = w0.cos();
    let sin_w0 = w0.sin();
    let alpha = sin_w0 / (2.0 * b.q);
    let a = 10.0_f64.powf(b.gain_db / 40.0);

    let (b0, b1, b2, a0, a1, a2) = match b.filter_type {
        FilterType::Peak => (
            1.0 + alpha * a,
            -2.0 * cos_w0,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos_w0,
            1.0 - alpha / a,
        ),
        FilterType::LowShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos_w0),
                a * ((a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos_w0),
                (a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
        FilterType::HighShelf => {
            let two_sqrt_a_alpha = 2.0 * a.sqrt() * alpha;
            (
                a * ((a + 1.0) + (a - 1.0) * cos_w0 + two_sqrt_a_alpha),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos_w0),
                a * ((a + 1.0) + (a - 1.0) * cos_w0 - two_sqrt_a_alpha),
                (a + 1.0) - (a - 1.0) * cos_w0 + two_sqrt_a_alpha,
                2.0 * ((a - 1.0) - (a + 1.0) * cos_w0),
                (a + 1.0) - (a - 1.0) * cos_w0 - two_sqrt_a_alpha,
            )
        }
        FilterType::HighPass => (
            (1.0 + cos_w0) / 2.0,
            -(1.0 + cos_w0),
            (1.0 + cos_w0) / 2.0,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        FilterType::LowPass => (
            (1.0 - cos_w0) / 2.0,
            1.0 - cos_w0,
            (1.0 - cos_w0) / 2.0,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
        FilterType::Notch => (
            1.0,
            -2.0 * cos_w0,
            1.0,
            1.0 + alpha,
            -2.0 * cos_w0,
            1.0 - alpha,
        ),
    };

    BiquadCoeffs {
        b0: b0 / a0,
        b1: b1 / a0,
        b2: b2 / a0,
        a1: a1 / a0,
        a2: a2 / a0,
    }
}

pub fn biquad_magnitude_db(band: &EqBand, eval_freq_hz: f64, sample_rate: f64) -> f64 {
    if !band.enabled {
        return 0.0;
    }
    let c = compute_biquad_coeffs(band, sample_rate);
    let w = 2.0 * PI * eval_freq_hz / sample_rate;
    let cos_w = w.cos();
    let sin_w = w.sin();
    let cos_2w = (2.0 * w).cos();
    let sin_2w = (2.0 * w).sin();

    let num_re = c.b0 + c.b1 * cos_w + c.b2 * cos_2w;
    let num_im = -(c.b1 * sin_w + c.b2 * sin_2w);
    let den_re = 1.0 + c.a1 * cos_w + c.a2 * cos_2w;
    let den_im = -(c.a1 * sin_w + c.a2 * sin_2w);

    let num_mag_sq = num_re * num_re + num_im * num_im;
    let den_mag_sq = (den_re * den_re + den_im * den_im).max(1e-30);

    10.0 * (num_mag_sq / den_mag_sq).max(1e-30).log10()
}

// ============================================================================
// File I/O & Persistence Helpers
// ============================================================================

fn get_app_data_dir() -> Result<PathBuf, String> {
    let base = dirs::config_dir().ok_or("Could not find %APPDATA% directory")?;
    let dir = base.join("BalanceEQ");
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to create AppData folder: {}", e))?;
    }
    Ok(dir)
}

fn get_generated_txt_path() -> Result<PathBuf, String> {
    Ok(get_app_data_dir()?.join("generated.txt"))
}

fn get_state_json_path() -> Result<PathBuf, String> {
    Ok(get_app_data_dir()?.join("state.json"))
}

fn get_apo_config_dir() -> PathBuf {
    PathBuf::from(r"C:\Program Files\EqualizerAPO\config")
}

fn get_apo_live_txt_path() -> PathBuf {
    get_apo_config_dir().join("balance_eq.txt")
}

fn atomic_write(target_path: &PathBuf, content: &str) -> Result<(), String> {
    let temp_path = target_path.with_extension("txt.tmp");
    {
        let mut tmp_file = File::create(&temp_path)
            .map_err(|e| format!("Failed to create temp file {:?}: {}", temp_path, e))?;
        tmp_file
            .write_all(content.as_bytes())
            .map_err(|e| format!("Failed to write temp file: {}", e))?;
        tmp_file
            .sync_all()
            .map_err(|e| format!("Failed to flush temp file: {}", e))?;
    }

    // Windows file-locking resilience: if Equalizer APO is reading target_path
    // at this exact millisecond, retry rename briefly before falling back.
    for attempt in 0..5 {
        if fs::rename(&temp_path, target_path).is_ok() {
            return Ok(());
        }
        if attempt < 4 {
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    }

    // Fallback direct write if rename was blocked by an external file lock
    fs::write(target_path, content.as_bytes())
        .map_err(|e| format!("Failed to write {:?}: {}", target_path, e))?;
    let _ = fs::remove_file(&temp_path);
    Ok(())
}

fn load_state_from_disk() -> AppState {
    if let Ok(state_path) = get_state_json_path() {
        if state_path.exists() {
            if let Ok(raw) = fs::read_to_string(&state_path) {
                match serde_json::from_str::<AppState>(&raw) {
                    Ok(mut parsed) => {
                        if !parsed.balance_db.is_finite() {
                            parsed.balance_db = 0.0;
                        }
                        parsed.balance_db = parsed.balance_db.clamp(-12.0, 12.0);
                        parsed.bands_l = parsed.bands_l.into_iter().map(|b| b.clamped()).collect();
                        parsed.bands_r = parsed.bands_r.into_iter().map(|b| b.clamped()).collect();
                        return parsed;
                    }
                    Err(_) => {
                        // Backup malformed state.json so we never crash on startup
                        let backup_path = state_path.with_extension("corrupted.json");
                        let _ = fs::copy(&state_path, &backup_path);
                    }
                }
            }
        }
    }
    AppState::default()
}


fn write_and_trigger_apo(apo_text: &str) -> Result<(), String> {
    let gen_path = get_generated_txt_path()?;
    atomic_write(&gen_path, apo_text)?;

    let apo_live = get_apo_live_txt_path();
    if get_apo_config_dir().exists() {
        let _ = atomic_write(&apo_live, apo_text);
    }
    Ok(())
}

fn save_state_to_disk(state: &AppState) {
    if let Ok(state_path) = get_state_json_path() {
        if let Ok(json) = serde_json::to_string_pretty(state) {
            let _ = fs::write(state_path, json);
        }
    }
}

// ============================================================================
// Milestone 4: Global Hotkeys & System Tray Helpers
// ============================================================================

fn apply_hotkey_or_tray_mutation<F>(app: &AppHandle, action_label: &str, mutator: F)
where
    F: FnOnce(&mut AppState),
{
    let managed = app.state::<ManagedState>();
    let mut guard = match managed.0.lock() {
        Ok(g) => g,
        Err(_) => return,
    };

    mutator(&mut guard);
    let snapshot = guard.clone();
    drop(guard);

    let apo_text = generate_apo_text(&snapshot);
    let _ = write_and_trigger_apo(&apo_text);
    save_state_to_disk(&snapshot);

    let _ = app.emit(
        "state-updated",
        HotkeyTriggeredPayload {
            action: action_label.to_string(),
            state: snapshot,
            apo_text,
        },
    );
}

fn register_configured_hotkeys(app: &AppHandle, cfg: &HotkeyConfig) -> Result<(), String> {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();

    if !cfg.enabled {
        return Ok(());
    }

    let parse_sc = |raw: &str, label: &str| -> Result<Shortcut, String> {
        Shortcut::from_str(raw.trim())
            .map_err(|e| format!("Invalid {} shortcut '{}': {}", label, raw, e))
    };

    let sc_left = parse_sc(&cfg.nudge_left, "Nudge Left")?;
    let sc_right = parse_sc(&cfg.nudge_right, "Nudge Right")?;
    let sc_reset = parse_sc(&cfg.reset_center, "Reset Center")?;

    gs.on_shortcut(sc_left, move |app_handle, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            apply_hotkey_or_tray_mutation(app_handle, "Nudge Left (-0.25 dB)", |st| {
                let next = (st.balance_db - 0.25).clamp(-12.0, 12.0);
                st.balance_db = (next * 4.0).round() / 4.0;
            });
        }
    })
    .map_err(|e| format!("Failed to register '{}': {}", cfg.nudge_left, e))?;

    gs.on_shortcut(sc_right, move |app_handle, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            apply_hotkey_or_tray_mutation(app_handle, "Nudge Right (+0.25 dB)", |st| {
                let next = (st.balance_db + 0.25).clamp(-12.0, 12.0);
                st.balance_db = (next * 4.0).round() / 4.0;
            });
        }
    })
    .map_err(|e| format!("Failed to register '{}': {}", cfg.nudge_right, e))?;

    gs.on_shortcut(sc_reset, move |app_handle, _shortcut, event| {
        if event.state == ShortcutState::Pressed {
            apply_hotkey_or_tray_mutation(app_handle, "Reset Center (0.00 dB)", |st| {
                st.balance_db = 0.0;
            });
        }
    })
    .map_err(|e| format!("Failed to register '{}': {}", cfg.reset_center, e))?;

    Ok(())
}

fn setup_system_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let open_item = MenuItem::with_id(app, "open", "Open BalanceEQ", true, None::<&str>)?;
    let bypass_item = MenuItem::with_id(app, "bypass", "Toggle Global Bypass", true, None::<&str>)?;
    let reset_item =
        MenuItem::with_id(app, "reset_balance", "Reset Balance (0 dB)", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit BalanceEQ", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[&open_item, &bypass_item, &reset_item, &sep, &quit_item],
    )?;

    let mut tray_builder = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("BalanceEQ — L/R Balance & Parametric EQ")
        .show_menu_on_left_click(false)
        .on_menu_event(|app_handle, event| match event.id.as_ref() {
            "open" => {
                if let Some(w) = app_handle.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.unminimize();
                    let _ = w.set_focus();
                }
            }
            "bypass" => {
                apply_hotkey_or_tray_mutation(app_handle, "Tray: Toggled Bypass", |st| {
                    st.bypass = !st.bypass;
                });
            }
            "reset_balance" => {
                apply_hotkey_or_tray_mutation(app_handle, "Tray: Reset Center (0.00 dB)", |st| {
                    st.balance_db = 0.0;
                });
            }
            "quit" => {
                app_handle.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app_handle = tray.app_handle();
                if let Some(w) = app_handle.get_webview_window("main") {
                    let is_visible = w.is_visible().unwrap_or(false);
                    let is_minimized = w.is_minimized().unwrap_or(false);
                    if is_visible && !is_minimized {
                        let _ = w.hide();
                    } else {
                        let _ = w.show();
                        let _ = w.unminimize();
                        let _ = w.set_focus();
                    }
                }
            }
        });

    if let Some(icon) = app.default_window_icon() {
        tray_builder = tray_builder.icon(icon.clone());
    }

    tray_builder.build(app)?;
    Ok(())
}

// ============================================================================
// Tauri Commands
// ============================================================================

#[tauri::command]
fn check_apo_status() -> Result<ApoStatus, String> {
    let gen_path = get_generated_txt_path()?;
    let gen_path_str = gen_path.to_string_lossy().to_string();
    let apo_live_path = get_apo_live_txt_path();
    let apo_live_str = apo_live_path.to_string_lossy().to_string();
    let include_line = "Include: balance_eq.txt".to_string();

    let apo_config_dir = get_apo_config_dir();
    let apo_config = apo_config_dir.join("config.txt");

    let apo_installed = apo_config_dir.exists() && apo_config.exists();
    let mut include_configured = false;

    if apo_config.exists() {
        if let Ok(config_text) = fs::read_to_string(&apo_config) {
            for line in config_text.lines() {
                if line.trim().eq_ignore_ascii_case("include: balance_eq.txt") {
                    include_configured = true;
                    break;
                }
            }
        }
    }

    let test_file = apo_config_dir.join(".balance_eq_write_test");
    let config_dir_writable = match File::create(&test_file) {
        Ok(_) => {
            let _ = fs::remove_file(&test_file);
            true
        }
        Err(_) => false,
    };

    Ok(ApoStatus {
        apo_installed,
        apo_config_path: apo_config.to_string_lossy().to_string(),
        include_configured,
        config_dir_writable,
        generated_file_path: gen_path_str,
        apo_live_file_path: apo_live_str,
        include_line_to_copy: include_line,
    })
}

#[tauri::command]
fn auto_configure_apo() -> Result<ApoStatus, String> {
    let status = check_apo_status()?;
    if !status.apo_installed {
        return Err("Equalizer APO config.txt not found.".to_string());
    }

    let apo_config = get_apo_config_dir().join("config.txt");
    let existing = fs::read_to_string(&apo_config)
        .map_err(|e| format!("Failed to read config.txt: {}", e))?;

    let mut new_lines: Vec<String> = existing
        .lines()
        .filter(|l| {
            let lower = l.trim().to_lowercase();
            !lower.contains("balanceeq\\generated.txt") && lower != "include: balance_eq.txt"
        })
        .map(|s| s.to_string())
        .collect();

    new_lines.push("Include: balance_eq.txt".to_string());
    let updated_content = new_lines.join("\r\n") + "\r\n";

    fs::write(&apo_config, updated_content)
        .map_err(|e| format!("Cannot write to config.txt: {}", e))?;

    check_apo_status()
}

#[tauri::command]
fn load_initial_state(managed: tauri::State<'_, ManagedState>) -> Result<AppState, String> {
    let state = managed
        .0
        .lock()
        .map_err(|_| "State lock poisoned".to_string())?
        .clone();

    let apo_text = generate_apo_text(&state);
    write_and_trigger_apo(&apo_text)?;

    if let Ok(status) = check_apo_status() {
        if status.config_dir_writable && !status.include_configured {
            let _ = auto_configure_apo();
        }
    }

    Ok(state)
}

#[tauri::command]
fn update_state(
    app: AppHandle,
    managed: tauri::State<'_, ManagedState>,
    state: AppState,
) -> Result<String, String> {
    let mut guard = managed
        .0
        .lock()
        .map_err(|_| "State lock poisoned".to_string())?;

    let hotkeys_changed = guard.hotkeys != state.hotkeys;
    *guard = state.clone();
    drop(guard);

    if hotkeys_changed {
        register_configured_hotkeys(&app, &state.hotkeys)?;
    }

    let apo_text = generate_apo_text(&state);
    write_and_trigger_apo(&apo_text)?;
    save_state_to_disk(&state);

    Ok(apo_text)
}

#[tauri::command]
fn get_autostart_enabled(app: AppHandle) -> Result<bool, String> {
    app.autolaunch()
        .is_enabled()
        .map_err(|e| format!("Failed to check Windows autostart: {}", e))
}

#[tauri::command]
fn set_autostart_enabled(app: AppHandle, enabled: bool) -> Result<bool, String> {
    let manager = app.autolaunch();
    if enabled {
        manager
            .enable()
            .map_err(|e| format!("Failed to enable Windows autostart: {}", e))?;
    } else {
        manager
            .disable()
            .map_err(|e| format!("Failed to disable Windows autostart: {}", e))?;
    }
    manager
        .is_enabled()
        .map_err(|e| format!("Failed to verify Windows autostart: {}", e))
}

#[tauri::command]
fn hide_to_tray(app: AppHandle) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("main") {
        w.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let initial_state = load_state_from_disk();
    let start_minimized = initial_state.start_minimized;
    let initial_hotkeys = initial_state.hotkeys.clone();

    // Ensure generated.txt is written immediately on app launch
    let initial_apo = generate_apo_text(&initial_state);
    let _ = write_and_trigger_apo(&initial_apo);

    tauri::Builder::default()
        .manage(ManagedState(Mutex::new(initial_state)))
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(move |app| {
            let handle = app.handle().clone();
            let _ = setup_system_tray(&handle);
            let _ = register_configured_hotkeys(&handle, &initial_hotkeys);

            if start_minimized {
                if let Some(w) = app.get_webview_window("main") {
                    let _ = w.hide();
                }
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                let managed = window.state::<ManagedState>();
                let close_to_tray = managed.0.lock().map(|s| s.close_to_tray).unwrap_or(true);
                if close_to_tray {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            check_apo_status,
            auto_configure_apo,
            load_initial_state,
            update_state,
            get_autostart_enabled,
            set_autostart_enabled,
            hide_to_tray,
            quit_app
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_balance_attenuation_never_boosts() {
        assert_eq!(compute_balance_attenuation(0.0), (0.0, 0.0));
        assert_eq!(compute_balance_attenuation(2.5), (-2.5, 0.0));
        assert_eq!(compute_balance_attenuation(-3.25), (0.0, -3.25));
        assert_eq!(compute_balance_attenuation(20.0), (-12.0, 0.0));
    }

    #[test]
    fn test_auto_headroom_calculation() {
        let bands = vec![
            EqBand {
                id: 1,
                enabled: true,
                filter_type: FilterType::Peak,
                freq_hz: 1000.0,
                gain_db: -4.0,
                q: 1.0,
            },
            EqBand {
                id: 2,
                enabled: true,
                filter_type: FilterType::LowShelf,
                freq_hz: 105.0,
                gain_db: 5.5,
                q: 0.7,
            },
        ];
        assert!((compute_channel_headroom(&bands) - (-5.5)).abs() < 1e-6);
    }

    #[test]
    fn test_golden_file_generator_linked() {
        let state = AppState {
            balance_db: 2.0,
            bypass: false,
            device_line: String::new(),
            setup_dismissed: true,
            link_channels: true,
            auto_headroom: true,
            bands_l: vec![
                EqBand {
                    id: 1,
                    enabled: true,
                    filter_type: FilterType::LowShelf,
                    freq_hz: 105.0,
                    gain_db: 4.5,
                    q: 0.71,
                },
                EqBand {
                    id: 2,
                    enabled: true,
                    filter_type: FilterType::Peak,
                    freq_hz: 3000.0,
                    gain_db: -3.5,
                    q: 2.0,
                },
            ],
            bands_r: Vec::new(),
            ..Default::default()
        };

        let output = generate_apo_text(&state);
        let expected = "\
# Generated by BalanceEQ - do not edit\r\n\
Channel: L\r\n\
Preamp: -6.50 dB\r\n\
Filter 1: ON LSC Fc 105.0 Hz Gain 4.50 dB Q 0.71\r\n\
Filter 2: ON PK Fc 3000.0 Hz Gain -3.50 dB Q 2.00\r\n\
Channel: R\r\n\
Preamp: -4.50 dB\r\n\
Filter 1: ON LSC Fc 105.0 Hz Gain 4.50 dB Q 0.71\r\n\
Filter 2: ON PK Fc 3000.0 Hz Gain -3.50 dB Q 2.00\r\n\
Channel: all\r\n";

        assert_eq!(output, expected);
    }
}

    #[test]
    fn test_malformed_and_nan_values_never_crash() {
        let bad_band = EqBand {
            id: 99,
            enabled: true,
            filter_type: FilterType::Peak,
            freq_hz: f64::NAN,
            gain_db: f64::INFINITY,
            q: -50.0,
        };
        let clamped = bad_band.clamped();
        assert_eq!(clamped.freq_hz, 1000.0);
        assert_eq!(clamped.gain_db, 0.0);
        assert_eq!(clamped.q, 0.1);

        let mag = biquad_magnitude_db(&bad_band, 1000.0, SAMPLE_RATE);
        assert!(mag.is_finite());
    }
