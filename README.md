# 🎧 BalanceEQ — Modern L/R Balance & Parametric EQ for Equalizer APO

A lightweight, dark-mode Windows 10/11 desktop controller for **Equalizer APO** built with **Tauri 2**, **Svelte 5**, **TypeScript**, and **Rust**.

Designed specifically for studio headphones and external USB audio interfaces (e.g., *Beyerdynamic DT 990 Pro 250Ω* on a *Focusrite Scarlett 2i2*) where Windows hides native L/R balance sliders or 3.5mm-to-6.35mm adapters introduce slight channel imbalances.

---
## 🤖 AI Disclosure
This project was developed with AI assistance for Rust/Tauri boilerplate and biquad math, directed and tested on Windows 11 with Equalizer APO and a Focusrite Scarlett 2i2.

## ✨ Key Features

- **Pure-Attenuation L/R Balance (`±12 dB`, `0.25 dB` steps):**
  - Never boosts the quieter side—only attenuates the louder side to prevent digital clipping.
- **OS-Wide Global Hotkeys:**
  - Nudge left/right balance on the fly from any application, DAW, or game even when BalanceEQ is hidden in the system tray:
    - `Ctrl + Alt + Left` → Nudge Left (`-0.25 dB`)
    - `Ctrl + Alt + Right` → Nudge Right (`+0.25 dB`)
    - `Ctrl + Alt + Down` → Reset to Center (`0.00 dB`)
- **Pro-Q Style Interactive Parametric EQ (Up to 16 Bands):**
  - Real-time RBJ Audio EQ Cookbook biquad magnitude response graph.
  - Supports **Peak (`PK`)**, **Low Shelf (`LSC`)**, **High Shelf (`HSC`)**, **High-Pass (`HPQ`)**, **Low-Pass (`LPQ`)**, and **Notch (`NO`)** filters.
  - **Linked (`L+R`)** or **Independent (`L / R`)** channel EQ modes.
  - **Auto-Headroom Protection:** Automatically subtracts maximum positive filter gain from channel preamp.
- **Zero Audio-Stream Overhead:**
  - BalanceEQ never touches your audio stream directly. It atomically writes configuration files that Equalizer APO hot-reloads in real time.
- **System Tray & Windows Autostart:**
  - Runs silently in the Windows system tray, supports Compact Flyout mode, and optionally launches minimized on Windows startup.

---

## 🛠️ Prerequisites

1. **Windows 10 or Windows 11** (64-bit).
2. **[Equalizer APO](https://sourceforge.net/projects/equalizerapo/)** installed and enabled on your output audio device via the Equalizer APO Configurator.

---

## 🚀 Equalizer APO One-Time Setup

BalanceEQ writes your live configuration to `%APPDATA%\BalanceEQ\generated.txt` (and `C:\Program Files\EqualizerAPO\config\balance_eq.txt` when writable).

1. Launch **BalanceEQ** and click **APO Setup** in the top bar.
2. Click **Auto-Fix config.txt** (or manually add the following line to `C:\Program Files\EqualizerAPO\config\config.txt`):
   ```text
   Include: balance_eq.txt
