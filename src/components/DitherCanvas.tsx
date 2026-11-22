import { useEffect, useRef } from "react";

export type DitherMotif = "reel" | "crt" | "scope" | "emblem";

interface DitherCanvasProps {
  motif: DitherMotif;
  /** Internal low-res pixel width (upscaled cleanly with pixelated rendering) */
  width?: number;
  /** Internal low-res pixel height */
  height?: number;
  className?: string;
  armed?: boolean;
}

// 4x4 Bayer ordered dithering threshold matrix normalized to [0, 1)
const BAYER_4X4 = [
  0 / 16, 8 / 16, 2 / 16, 10 / 16,
  12 / 16, 4 / 16, 14 / 16, 6 / 16,
  3 / 16, 11 / 16, 1 / 16, 9 / 16,
  15 / 16, 7 / 16, 13 / 16, 5 / 16,
];

function sampleMotif(
  motif: DitherMotif,
  x: number,
  y: number,
  w: number,
  h: number,
  t: number,
  armed: boolean,
): number {
  const nx = (x - w * 0.5) / (h * 0.5);
  const ny = (y - h * 0.5) / (h * 0.5);
  const aspect = w / h;

  if (motif === "reel") {
    // Dual-hub studio replay tape deck with spinning dithered reels
    const leftCx = -0.68;
    const rightCx = 0.68;
    const cy = -0.02;
    const rOuter = 0.58;
    const rHub = 0.18;

    const dl = Math.hypot(nx - leftCx, ny - cy);
    const dr = Math.hypot(nx - rightCx, ny - cy);

    // Subtle studio floor horizon dither
    let v = ny > 0.68 ? 0.18 + ((ny - 0.68) * 0.6) : 0.04;

    // Tape path connecting both reels
    if (Math.abs(ny - (cy + rOuter - 0.04)) < 0.035 && nx > leftCx && nx < rightCx) {
      v = Math.max(v, 0.92);
    }

    // Center Klopping diamond badge
    const cd = Math.abs(nx) + Math.abs(ny - 0.08);
    if (cd < 0.14) {
      v = cd > 0.095 ? 0.95 : armed ? 0.85 : 0.35;
    }

    const drawReel = (dx: number, dy: number, dist: number, phaseOffset: number) => {
      if (dist > rOuter) return;
      const angle = Math.atan2(dy, dx) + t * (armed ? 1.4 : 0.35) + phaseOffset;
      // Outer rim
      if (dist > rOuter - 0.055) {
        v = 0.95;
        return;
      }
      // Center hub
      if (dist < rHub) {
        v = dist < 0.06 ? 0.05 : 0.88;
        return;
      }
      // Three technical cutout spokes + directional lighting
      const spoke = Math.sin(angle * 3);
      const light = 0.5 + 0.35 * (dx * -0.7 + dy * -0.7);
      if (spoke > 0.52 && dist > rHub + 0.06 && dist < rOuter - 0.11) {
        v = 0.08;
      } else {
        v = Math.max(0.18, Math.min(0.82, light * 0.72));
      }
    };

    drawReel(nx - leftCx, ny - cy, dl, 0);
    drawReel(nx - rightCx, ny - cy, dr, 1.05);

    // Corner registration ticks
    if ((Math.abs(nx) > aspect - 0.16 && Math.abs(ny) > 0.82) && (x % 2 === 0 || y % 2 === 0)) {
      v = 0.5;
    }
    return v;
  }

  if (motif === "crt") {
    // Wireframe CRT display + sweeping dithered scan bar
    const gx = Math.abs(nx) / aspect;
    const gy = Math.abs(ny);
    let v = 0.05;

    // Perspective grid lines
    const gridX = Math.abs(((nx * 3.5) % 1 + 1) % 1 - 0.5);
    const gridY = Math.abs(((ny * 3.5) % 1 + 1) % 1 - 0.5);
    if (gridX > 0.465 || gridY > 0.465) {
      v = 0.24;
    }

    // Sweeping horizontal phosphor beam
    const beamY = Math.sin(t * 0.9) * 0.75;
    const beamDist = Math.abs(ny - beamY);
    if (beamDist < 0.28) {
      v = Math.max(v, (1 - beamDist / 0.28) * 0.62);
    }

    // Center target reticle diamond
    const d = Math.abs(nx) + Math.abs(ny);
    if (Math.abs(d - 0.48) < 0.045) v = 0.95;
    if (Math.abs(nx) < 0.24 && Math.abs(ny) < 0.24 && (Math.abs(nx) > 0.2 || Math.abs(ny) > 0.2)) {
      v = 0.9;
    }
    if (d < 0.1) v = 0.92;

    // Vignette border frame
    if (gx > 0.93 || gy > 0.88) v = 0.78;
    return v;
  }

  if (motif === "scope") {
    // Oscilloscope dual-harmonic waveform + dithered vertical gradient
    let v = 0.04;
    // Dotted baseline + graticule
    if (Math.abs(ny) < 0.03 && x % 3 === 0) v = 0.45;
    if (x % 16 === 0 && y % 4 === 0) v = 0.28;

    const wave1 = Math.sin(nx * 3.6 + t * 2.0) * 0.42 + Math.sin(nx * 7.2 - t * 1.2) * 0.16;
    const wave2 = Math.cos(nx * 2.4 - t * 1.4) * 0.28;

    const d1 = Math.abs(ny - wave1);
    const d2 = Math.abs(ny - wave2);

    if (d1 < 0.065) {
      v = 0.96;
    } else if (d1 < 0.32) {
      v = Math.max(v, (1 - d1 / 0.32) * 0.48);
    }

    if (d2 < 0.045) {
      v = Math.max(v, 0.75);
    }
    return v;
  }

  // motif === "emblem": Shaded geometric sphere + Klopping diamond wireframe
  const r = Math.hypot(nx, ny);
  let v = 0.04;
  if (r < 0.72) {
    // 3D directional lighting on a sphere
    const z = Math.sqrt(Math.max(0, 0.72 * 0.72 - r * r));
    const lx = Math.cos(t * 0.7) * 0.65;
    const ly = -0.52;
    const lz = 0.62;
    const ndl = (nx * lx + ny * ly + z * lz) / 0.72;
    v = Math.max(0.08, Math.min(0.92, ndl * 0.78 + 0.2));
  }
  // Crisp diamond outline overlay
  const diamond = Math.abs(nx) + Math.abs(ny);
  if (Math.abs(diamond - 0.82) < 0.045) v = 0.98;
  return v;
}

export function DitherCanvas({
  motif,
  width = 160,
  height = 88,
  className = "",
  armed = false,
}: DitherCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const ctx = canvas.getContext("2d", { alpha: false });
    if (!ctx) return;

    const reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const imgData = ctx.createImageData(width, height);
    const data = imgData.data;

    const getPalette = () => {
      const isLight = document.documentElement.dataset.theme === "light";
      // 1-bit Studio ink & paper RGB pairs
      return isLight
        ? { fg: [12, 12, 12], bg: [244, 244, 239] }
        : { fg: [242, 242, 242], bg: [8, 8, 8] };
    };

    let palette = getPalette();
    let rafId = 0;
    let lastFrame = 0;
    const start = performance.now();

    const render = (now: number) => {
      // Cap procedural pixel animation to ~18fps for authentic retro studio feel & zero CPU drain
      if (now - lastFrame >= 55 || lastFrame === 0) {
        lastFrame = now;
        const t = reducedMotion ? 0.8 : (now - start) / 1000;
        const { fg, bg } = palette;

        for (let y = 0; y < height; y++) {
          const bayerRow = (y & 3) * 4;
          for (let x = 0; x < width; x++) {
            const lum = sampleMotif(motif, x, y, width, height, t, armed);
            const threshold = BAYER_4X4[bayerRow + (x & 3)];
            const on = lum > threshold;
            const c = on ? fg : bg;
            const idx = (y * width + x) * 4;
            data[idx] = c[0];
            data[idx + 1] = c[1];
            data[idx + 2] = c[2];
            data[idx + 3] = 255;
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
      palette = getPalette();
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
  }, [motif, width, height, armed]);

  return (
    <canvas
      ref={canvasRef}
      width={width}
      height={height}
      className={`dither-canvas ${className}`.trim()}
      aria-hidden="true"
    />
  );
}

/**
 * Generates a crisp fixed-width ASCII/Unicode block meter for telemetry readouts.
 * Example: buildAsciiMeter(0.65, 12) => "████████░░░░"
 */
export function buildAsciiMeter(fraction: number, cells = 12): string {
  const clamped = Math.max(0, Math.min(1, fraction));
  const exact = clamped * cells;
  const full = Math.floor(exact);
  const rem = exact - full;
  let out = "█".repeat(full);
  if (full < cells) {
    out += rem >= 0.65 ? "▓" : rem >= 0.3 ? "▒" : "░";
    out += "░".repeat(Math.max(0, cells - full - 1));
  }
  return out;
}
