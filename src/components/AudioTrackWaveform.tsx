import { useCallback, useEffect, useRef, useState } from "react";
import type { PointerEvent as ReactPointerEvent } from "react";

interface AudioTrackWaveformProps {
  peaks: number[];
  durationSecs: number;
  currentTime: number;
  trimStart: number;
  trimEnd: number;
  volume: number;
  audible: boolean;
  solo: boolean;
  trackName: string;
  onSeek: (secs: number) => void;
}

/**
 * Crisp 1-bit pixel studio waveform lane aligned 1:1 with the master trim timeline.
 * Clicking or dragging anywhere on the waveform seeks the playhead immediately.
 */
export function AudioTrackWaveform({
  peaks,
  durationSecs,
  currentTime,
  trimStart,
  trimEnd,
  volume,
  audible,
  solo,
  trackName,
  onSeek,
}: AudioTrackWaveformProps) {
  const wrapRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const draggingRef = useRef(false);
  const [size, setSize] = useState({ width: 320, height: 36 });
  const [themeTick, setThemeTick] = useState(0);

  // Track container size for crisp DPR-scaled canvas rendering.
  useEffect(() => {
    const el = wrapRef.current;
    if (!el) return;
    const update = () => {
      const rect = el.getBoundingClientRect();
      const w = Math.max(60, Math.round(rect.width));
      const h = Math.max(28, Math.round(rect.height));
      setSize((prev) => (prev.width === w && prev.height === h ? prev : { width: w, height: h }));
    };
    update();
    const ro = new ResizeObserver(update);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // Redraw when dark/light theme changes on <html>.
  useEffect(() => {
    const mo = new MutationObserver(() => setThemeTick((t) => t + 1));
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme"] });
    return () => mo.disconnect();
  }, []);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (!canvas) return;
    const dpr = Math.min(window.devicePixelRatio || 1, 2);
    const { width, height } = size;
    if (canvas.width !== Math.round(width * dpr) || canvas.height !== Math.round(height * dpr)) {
      canvas.width = Math.round(width * dpr);
      canvas.height = Math.round(height * dpr);
    }
    const ctx = canvas.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, width, height);

    const cs = getComputedStyle(canvas);
    const accent = cs.getPropertyValue("--accent").trim() || "#f4f4f4";
    const textSecondary = cs.getPropertyValue("--text-secondary").trim() || "#9c9c9c";
    const borderSubtle = cs.getPropertyValue("--border-subtle").trim() || "#2c2c2c";
    const warningText = cs.getPropertyValue("--warning-text").trim() || "#fbbf24";
    const danger = cs.getPropertyValue("--danger").trim() || "#ef233c";

    const dur = Math.max(0.01, durationSecs);
    const startFrac = Math.max(0, Math.min(1, trimStart / dur));
    const endFrac = Math.max(startFrac, Math.min(1, trimEnd / dur));
    const playFrac = Math.max(0, Math.min(1, currentTime / dur));

    const startX = Math.round(startFrac * width);
    const endX = Math.round(endFrac * width);
    const playX = Math.round(playFrac * width);
    const midY = Math.floor(height / 2);

    // Dimmed regions outside the trim selection
    ctx.fillStyle = "rgba(0, 0, 0, 0.34)";
    if (startX > 0) ctx.fillRect(0, 0, startX, height);
    if (endX < width) ctx.fillRect(endX, 0, width - endX, height);

    // Center zero-crossing reference line
    ctx.fillStyle = borderSubtle;
    ctx.fillRect(0, midY, width, 1);

    // Draw mirrored pixel waveform bars
    if (peaks.length > 0) {
      const barStep = 3; // 2px bar + 1px gap
      const barWidth = 2;
      const barCount = Math.max(1, Math.floor(width / barStep));
      const maxHalfH = Math.max(4, midY - 2);
      const gainScale = audible ? Math.max(0.08, volume) : 0.45;

      for (let i = 0; i < barCount; i++) {
        const x = i * barStep;
        const binStart = Math.floor((i / barCount) * peaks.length);
        const binEnd = Math.max(binStart + 1, Math.floor(((i + 1) / barCount) * peaks.length));
        let peak = 0;
        for (let b = binStart; b < binEnd && b < peaks.length; b++) {
          if (peaks[b] > peak) peak = peaks[b];
        }

        // Mild perceptual boost so quiet speech stays clearly readable
        const visual = Math.pow(peak, 0.72) * gainScale;
        const clipped = audible && visual > 1.02;
        const clamped = Math.min(1, visual);
        const halfH = Math.max(1, Math.round(clamped * maxHalfH));

        const inRange = x >= startX && x <= endX;
        const beforePlayhead = x <= playX;

        if (!audible) {
          ctx.fillStyle = borderSubtle;
        } else if (!inRange) {
          ctx.fillStyle = borderSubtle;
        } else if (clipped) {
          ctx.fillStyle = warningText;
        } else if (solo) {
          ctx.fillStyle = beforePlayhead ? warningText : accent;
        } else {
          ctx.fillStyle = beforePlayhead ? accent : textSecondary;
        }

        ctx.fillRect(x, midY - halfH, barWidth, halfH * 2 + 1);
      }
    }

    // Trim boundary hairlines synced with top timeline handles
    ctx.fillStyle = accent;
    if (startX > 0 && startX < width) {
      ctx.fillRect(startX, 0, 1, height);
    }
    if (endX > 0 && endX < width) {
      ctx.fillRect(Math.max(0, endX - 1), 0, 1, height);
    }

    // Playhead vertical cursor
    ctx.fillStyle = danger;
    ctx.fillRect(Math.min(width - 2, Math.max(0, playX)), 0, 2, height);
  }, [peaks, durationSecs, currentTime, trimStart, trimEnd, volume, audible, solo, size, themeTick]);

  const seekFromClientX = useCallback(
    (clientX: number) => {
      const el = wrapRef.current;
      if (!el || durationSecs <= 0) return;
      const rect = el.getBoundingClientRect();
      const frac = Math.max(0, Math.min(1, (clientX - rect.left) / Math.max(1, rect.width)));
      onSeek(frac * durationSecs);
    },
    [durationSecs, onSeek],
  );

  const handlePointerDown = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    draggingRef.current = true;
    e.currentTarget.setPointerCapture(e.pointerId);
    seekFromClientX(e.clientX);
  };

  const handlePointerMove = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!draggingRef.current) return;
    seekFromClientX(e.clientX);
  };

  const handlePointerUp = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!draggingRef.current) return;
    draggingRef.current = false;
    try {
      e.currentTarget.releasePointerCapture(e.pointerId);
    } catch {
      // Already released
    }
  };

  return (
    <div
      ref={wrapRef}
      className="waveform-lane"
      data-audible={audible ? "true" : "false"}
      role="presentation"
      title={`Scrub ${trackName} waveform`}
      onPointerDown={handlePointerDown}
      onPointerMove={handlePointerMove}
      onPointerUp={handlePointerUp}
      onPointerCancel={handlePointerUp}
    >
      <canvas ref={canvasRef} className="waveform-canvas" />
    </div>
  );
}
