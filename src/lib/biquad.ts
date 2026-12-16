export type FilterType =
  | "Peak"
  | "LowShelf"
  | "HighShelf"
  | "HighPass"
  | "LowPass"
  | "Notch";

export interface EqBand {
  id: number;
  enabled: boolean;
  filter_type: FilterType;
  freq_hz: number;
  gain_db: number;
  q: number;
}

export const SAMPLE_RATE = 48000;
export const MAX_BANDS = 16;

export function filterUsesGain(type: FilterType): boolean {
  return type === "Peak" || type === "LowShelf" || type === "HighShelf";
}

export function computeChannelHeadroom(bands: EqBand[]): number {
  let maxPos = 0;
  for (const b of bands.slice(0, MAX_BANDS)) {
    if (b.enabled && filterUsesGain(b.filter_type) && b.gain_db > maxPos) {
      maxPos = Math.min(18, b.gain_db);
    }
  }
  return maxPos > 0 ? -maxPos : 0;
}

export interface BiquadCoeffs {
  b0: number;
  b1: number;
  b2: number;
  a1: number;
  a2: number;
}

export function computeBiquadCoeffs(
  band: EqBand,
  sampleRate = SAMPLE_RATE
): BiquadCoeffs {
  const freq = Math.max(20, Math.min(20000, band.freq_hz));
  const gain = Math.max(-18, Math.min(18, band.gain_db));
  const q = Math.max(0.1, Math.min(10, band.q));

  const w0 = (2 * Math.PI * freq) / sampleRate;
  const cosW0 = Math.cos(w0);
  const sinW0 = Math.sin(w0);
  const alpha = sinW0 / (2 * q);
  const A = Math.pow(10, gain / 40);

  let b0 = 1,
    b1 = 0,
    b2 = 0,
    a0 = 1,
    a1 = 0,
    a2 = 0;

  switch (band.filter_type) {
    case "Peak":
      b0 = 1 + alpha * A;
      b1 = -2 * cosW0;
      b2 = 1 - alpha * A;
      a0 = 1 + alpha / A;
      a1 = -2 * cosW0;
      a2 = 1 - alpha / A;
      break;
    case "LowShelf": {
      const twoSqrtAAlpha = 2 * Math.sqrt(A) * alpha;
      b0 = A * (A + 1 - (A - 1) * cosW0 + twoSqrtAAlpha);
      b1 = 2 * A * (A - 1 - (A + 1) * cosW0);
      b2 = A * (A + 1 - (A - 1) * cosW0 - twoSqrtAAlpha);
      a0 = A + 1 + (A - 1) * cosW0 + twoSqrtAAlpha;
      a1 = -2 * (A - 1 + (A + 1) * cosW0);
      a2 = A + 1 + (A - 1) * cosW0 - twoSqrtAAlpha;
      break;
    }
    case "HighShelf": {
      const twoSqrtAAlpha = 2 * Math.sqrt(A) * alpha;
      b0 = A * (A + 1 + (A - 1) * cosW0 + twoSqrtAAlpha);
      b1 = -2 * A * (A - 1 + (A + 1) * cosW0);
      b2 = A * (A + 1 + (A - 1) * cosW0 - twoSqrtAAlpha);
      a0 = A + 1 - (A - 1) * cosW0 + twoSqrtAAlpha;
      a1 = 2 * (A - 1 - (A + 1) * cosW0);
      a2 = A + 1 - (A - 1) * cosW0 - twoSqrtAAlpha;
      break;
    }
    case "HighPass":
      b0 = (1 + cosW0) / 2;
      b1 = -(1 + cosW0);
      b2 = (1 + cosW0) / 2;
      a0 = 1 + alpha;
      a1 = -2 * cosW0;
      a2 = 1 - alpha;
      break;
    case "LowPass":
      b0 = (1 - cosW0) / 2;
      b1 = 1 - cosW0;
      b2 = (1 - cosW0) / 2;
      a0 = 1 + alpha;
      a1 = -2 * cosW0;
      a2 = 1 - alpha;
      break;
    case "Notch":
      b0 = 1;
      b1 = -2 * cosW0;
      b2 = 1;
      a0 = 1 + alpha;
      a1 = -2 * cosW0;
      a2 = 1 - alpha;
      break;
  }

  return {
    b0: b0 / a0,
    b1: b1 / a0,
    b2: b2 / a0,
    a1: a1 / a0,
    a2: a2 / a0,
  };
}

export function evaluateBandMagnitudeDb(
  band: EqBand,
  evalFreqHz: number,
  sampleRate = SAMPLE_RATE
): number {
  if (!band.enabled) return 0;
  const c = computeBiquadCoeffs(band, sampleRate);
  const w = (2 * Math.PI * evalFreqHz) / sampleRate;
  const cosW = Math.cos(w);
  const sinW = Math.sin(w);
  const cos2W = Math.cos(2 * w);
  const sin2W = Math.sin(2 * w);

  const numRe = c.b0 + c.b1 * cosW + c.b2 * cos2W;
  const numIm = -(c.b1 * sinW + c.b2 * sin2W);
  const denRe = 1 + c.a1 * cosW + c.a2 * cos2W;
  const denIm = -(c.a1 * sinW + c.a2 * sin2W);

  const numMagSq = numRe * numRe + numIm * numIm;
  const denMagSq = Math.max(1e-30, denRe * denRe + denIm * denIm);

  return 10 * Math.log10(Math.max(1e-30, numMagSq / denMagSq));
}
