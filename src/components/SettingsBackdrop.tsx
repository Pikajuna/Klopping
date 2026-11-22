import { useEffect, useRef } from "react";

export type SettingsBackdropVariant = "sources" | "audio" | "settings";

interface SettingsBackdropProps {
  variant: SettingsBackdropVariant;
}

// 4x4 Bayer ordered dithering threshold matrix normalized to [0, 1)
const BAYER_4X4 = [
  0 / 16, 8 / 16, 2 / 16, 10 / 16,
  12 / 16, 4 / 16, 14 / 16, 6 / 16,
  3 / 16, 11 / 16, 1 / 16, 9 / 16,
  15 / 16, 7 / 16, 13 / 16, 5 / 16,
];

// Low-res studio canvas upscaled with crisp pixelated rendering for authentic 1-bit Bayer art
const CANVAS_W = 320;
const CANVAS_H = 180;

interface WaveSpec {
  // Primary sweeping wave parameters
  y1Base: number;
  amp1: number;
  freq1: number;
  phase1: number;
  tilt1: number;
  // Secondary counter-wave parameters
  y2Base: number;
  amp2: number;
  freq2: number;
  phase2: number;
  tilt2: number;
  // Harmonic diamond-contour modulation
  contourFreq: number;
}

const VARIANT_SPECS: Record<SettingsBackdropVariant, WaveSpec> = {
  sources: {
    y1Base: -0.24,
    amp1: 0.34,
    freq1: 2.35,
    phase1: 0.3,
    tilt1: 0.22,
    y2Base: 0.3,
    amp2: 0.36,
    freq2: 1.95,
    phase2: 2.1,
    tilt2: -0.26,
    contourFreq: 16.0,
  },
  audio: {
    y1Base: -0.18,
    amp1: 0.38,
    freq1: 3.1,
    phase1: 1.1,
    tilt1: 0.14,
    y2Base: 0.24,
    amp2: 0.32,
    freq2: 2.6,
    phase2: 3.4,
    tilt2: -0.18,
    contourFreq: 18.0,
  },
  settings: {
    y1Base: -0.28,
    amp1: 0.36,
    freq1: 2.15,
    phase1: 0.85,
    tilt1: 0.3,
    y2Base: 0.28,
    amp2: 0.38,
    freq2: 1.8,
    phase2: 2.75,
    tilt2: -0.32,
    contourFreq: 15.0,
  },
};

/**
 * Evaluates a hollow, non-filled thermal-gradient wave field with crisp
 * geometric contour isolines and diamond-harmonic interference.
 */
function sampleThermalWaves(
  nx: number,
  ny: number,
  t: number,
  spec: WaveSpec,
): number {
  // Wave 1: full-width sweeping thermal crest (upper-left -> lower-right)
  const w1 =
    spec.y1Base +
    nx * spec.tilt1 +
    Math.sin(nx * spec.freq1 + t * 0.22 + spec.phase1) * spec.amp1 +
    Math.cos(nx * spec.freq1 * 0.52 - t * 0.14) * (spec.amp1 * 0.34);

  // Wave 2: sweeping counter-wave (lower-left -> upper-right)
  const w2 =
    spec.y2Base +
    nx * spec.tilt2 +
    Math.cos(nx * spec.freq2 - t * 0.18 + spec.phase2) * spec.amp2 +
    Math.sin(nx * spec.freq2 * 0.65 + t * 0.12) * (spec.amp2 * 0.3);

  const d1 = Math.abs(ny - w1);
  const d2 = Math.abs(ny - w2);

  // Smooth thermal falloff around each wave spine (never solid filled blocks)
  const thermal1 = Math.exp(-(d1 * d1) * 7.8);
  const thermal2 = Math.exp(-(d2 * d2) * 7.2);

  // Hollow stepped thermal contour isolines radiating outward from each wave
  const iso1 = Math.pow(Math.abs(Math.sin(d1 * spec.contourFreq)), 10) * thermal1 * 0.92;
  const iso2 = Math.pow(Math.abs(Math.sin(d2 * spec.contourFreq)), 10) * thermal2 * 0.88;

  // Soft dithered thermal halo gradient (capped well below 1.0 so it stays airy & stippled)
  const halo1 = thermal1 * 0.42;
  const halo2 = thermal2 * 0.38;

  // Geometric L1-diamond interference shimmer where the two thermal waves cross
  const cross = thermal1 * thermal2;
  const diamondWave =
    cross > 0.04
      ? Math.pow(
          Math.abs(
            Math.sin((Math.abs(nx) + Math.abs(ny)) * 14.0 - t * 0.35),
          ),
          6,
        ) *
        cross *
        0.95
      : 0;

  return Math.min(0.86, Math.max(iso1, iso2, halo1 + halo2 * 0.72, diamondWave));
}

export function SettingsBackdrop({ variant }: SettingsBackdropProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d", { alpha: true });
    if (!ctx) return;

    const spec = VARIANT_SPECS[variant];
    const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const imgData = ctx.createImageData(CANVAS_W, CANVAS_H);
    const data = imgData.data;

    const getInkColor = (): [number, number, number] => {
      const isLight = document.documentElement.dataset.theme === "light";
      return isLight ? [12, 12, 12] : [244, 244, 244];
    };

    let ink = getInkColor();
    let rafId = 0;
    let lastFrame = 0;
    const start = performance.now();

    const render = (now: number) => {
      // Gentle ~12fps drift for calm ambient motion & negligible CPU usage
      if (now - lastFrame >= 84 || lastFrame === 0) {
        lastFrame = now;
        const t = reducedMotion ? 1.4 : (now - start) / 1000;
        const [r, g, b] = ink;

        for (let y = 0; y < CANVAS_H; y++) {
          const bayerRow = (y & 3) * 4;
          const ny = (y / (CANVAS_H - 1)) * 2 - 1;
          for (let x = 0; x < CANVAS_W; x++) {
            const nx = (x / (CANVAS_W - 1)) * 2 - 1;
            const lum = sampleThermalWaves(nx, ny, t, spec);
            const threshold = BAYER_4X4[bayerRow + (x & 3)];
            const idx = (y * CANVAS_W + x) * 4;
            if (lum > threshold) {
              data[idx] = r;
              data[idx + 1] = g;
              data[idx + 2] = b;
              data[idx + 3] = 255;
            } else {
              data[idx + 3] = 0;
            }
          }
        }
        ctx.putImageData(imgData, 0, 0);
      }

      if (!reducedMotion) {
        rafId = window.requestAnimationFrame(render);
      }
    };

    rafId = window.requestAnimationFrame(render);

    const observer = new MutationObserver(() => {
      ink = getInkColor();
      lastFrame = 0;
      if (reducedMotion) {
        render(performance.now());
      }
    });
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ["data-theme"],
    });

    return () => {
      window.cancelAnimationFrame(rafId);
      observer.disconnect();
    };
  }, [variant]);

  return (
    <div className="settings-backdrop" data-variant={variant} aria-hidden="true">
      <canvas
        ref={canvasRef}
        width={CANVAS_W}
        height={CANVAS_H}
        className="dither-canvas settings-backdrop-canvas"
      />
    </div>
  );
}
