export type SettingsBackdropVariant = "sources" | "audio" | "settings";

interface SettingsBackdropProps {
  variant: SettingsBackdropVariant;
}

const VARIANT_META: Record<
  SettingsBackdropVariant,
  { leftCode: string; rightCode: string; bottomCode: string }
> = {
  sources: {
    leftCode: "CH::01 // DXGI",
    rightCode: "FRAME // 16:9",
    bottomCode: "CAPTURE MATRIX :: BAYER-4X4",
  },
  audio: {
    leftCode: "BUS::48KHZ // AAC",
    rightCode: "GAIN // -INF..+6DB",
    bottomCode: "SIGNAL PATH :: MULTI-TRACK",
  },
  settings: {
    leftCode: "ENC::VBR // BT.709",
    rightCode: "BUF::RING // RAM",
    bottomCode: "KLOPPING STUDIO // 1-BIT DECK",
  },
};

export function SettingsBackdrop({ variant }: SettingsBackdropProps) {
  const meta = VARIANT_META[variant];

  return (
    <div className="settings-backdrop" data-variant={variant} aria-hidden="true">
      {/* Subtle 1-bit blueprint drafting grid + corner registration ticks */}
      <div className="settings-backdrop-grid" />
      <div className="settings-backdrop-horizon" />

      {/* Left flank architectural pixel art */}
      <div className="settings-art-flank settings-art-flank--left">
        <span className="settings-art-code mono">{meta.leftCode}</span>

        {variant === "sources" && (
          <svg
            className="settings-art-svg"
            viewBox="0 0 220 320"
            fill="none"
            shapeRendering="crispEdges"
          >
            {/* Wireframe CRT monitor frame */}
            <rect x="16" y="24" width="168" height="116" stroke="currentColor" strokeWidth="2" />
            <rect x="26" y="34" width="148" height="96" stroke="currentColor" strokeWidth="1" strokeDasharray="4 4" />
            {/* Target reticle inside monitor */}
            <line x1="100" y1="54" x2="100" y2="110" stroke="currentColor" strokeWidth="1" />
            <line x1="72" y1="82" x2="128" y2="82" stroke="currentColor" strokeWidth="1" />
            <rect x="86" y="68" width="28" height="28" stroke="currentColor" strokeWidth="2" />
            <rect x="97" y="79" width="6" height="6" fill="currentColor" />
            {/* Monitor stand */}
            <rect x="88" y="140" width="24" height="14" stroke="currentColor" strokeWidth="2" />
            <rect x="60" y="154" width="80" height="8" fill="currentColor" />
            {/* Scanline cascade bars */}
            <rect x="16" y="186" width="132" height="2" fill="currentColor" />
            <rect x="16" y="198" width="96" height="2" fill="currentColor" />
            <rect x="16" y="210" width="156" height="2" fill="currentColor" />
            <rect x="16" y="222" width="64" height="2" fill="currentColor" />
            {/* Isometric capture window stack */}
            <rect x="24" y="244" width="76" height="50" stroke="currentColor" strokeWidth="1.5" />
            <rect x="24" y="244" width="76" height="10" fill="currentColor" />
            <rect x="44" y="258" width="76" height="50" stroke="currentColor" strokeWidth="1.5" />
          </svg>
        )}

        {variant === "audio" && (
          <svg
            className="settings-art-svg"
            viewBox="0 0 220 320"
            fill="none"
            shapeRendering="crispEdges"
          >
            {/* Stepped 1-bit oscilloscope waveform */}
            <path
              d="M12 88 H32 V64 H48 V40 H64 V112 H80 V136 H96 V72 H112 V52 H128 V104 H144 V120 H160 V88 H188"
              stroke="currentColor"
              strokeWidth="2"
            />
            <line x1="12" y1="88" x2="188" y2="88" stroke="currentColor" strokeWidth="1" strokeDasharray="3 5" />
            {/* Pixel EQ column array */}
            {[
              { x: 20, h: 44 },
              { x: 38, h: 72 },
              { x: 56, h: 96 },
              { x: 74, h: 58 },
              { x: 92, h: 112 },
              { x: 110, h: 84 },
              { x: 128, h: 48 },
              { x: 146, h: 66 },
            ].map((bar) => (
              <g key={bar.x}>
                <rect
                  x={bar.x}
                  y={286 - bar.h}
                  width="10"
                  height={bar.h}
                  stroke="currentColor"
                  strokeWidth="1.5"
                />
                <rect x={bar.x + 2} y={286 - bar.h + 4} width="6" height="4" fill="currentColor" />
                <rect x={bar.x + 2} y={286 - bar.h + 12} width="6" height="4" fill="currentColor" />
                <rect x={bar.x + 2} y={286 - bar.h + 20} width="6" height="4" fill="currentColor" />
              </g>
            ))}
            <line x1="14" y1="292" x2="174" y2="292" stroke="currentColor" strokeWidth="2" />
          </svg>
        )}

        {variant === "settings" && (
          <svg
            className="settings-art-svg"
            viewBox="0 0 220 320"
            fill="none"
            shapeRendering="crispEdges"
          >
            {/* Oversized Klopping diamond-in-square blueprint emblem */}
            <polygon
              points="100,18 182,100 100,182 18,100"
              stroke="currentColor"
              strokeWidth="2"
            />
            <polygon
              points="100,42 158,100 100,158 42,100"
              stroke="currentColor"
              strokeWidth="1"
              strokeDasharray="4 4"
            />
            <rect x="64" y="64" width="72" height="72" stroke="currentColor" strokeWidth="2" />
            <polygon points="100,82 118,100 100,118 82,100" fill="currentColor" />
            {/* Registration crosshairs */}
            <line x1="100" y1="4" x2="100" y2="30" stroke="currentColor" strokeWidth="1" />
            <line x1="100" y1="170" x2="100" y2="196" stroke="currentColor" strokeWidth="1" />
            <line x1="4" y1="100" x2="30" y2="100" stroke="currentColor" strokeWidth="1" />
            <line x1="170" y1="100" x2="196" y2="100" stroke="currentColor" strokeWidth="1" />
            {/* Stepped bit-matrix blocks */}
            <rect x="24" y="220" width="24" height="24" stroke="currentColor" strokeWidth="1.5" />
            <rect x="56" y="220" width="24" height="24" fill="currentColor" />
            <rect x="88" y="220" width="24" height="24" stroke="currentColor" strokeWidth="1.5" />
            <rect x="24" y="252" width="24" height="24" fill="currentColor" />
            <rect x="56" y="252" width="24" height="24" stroke="currentColor" strokeWidth="1.5" />
            <rect x="88" y="252" width="24" height="24" stroke="currentColor" strokeWidth="1.5" strokeDasharray="3 3" />
            <rect x="120" y="252" width="24" height="24" fill="currentColor" />
          </svg>
        )}
      </div>

      {/* Right flank architectural pixel art */}
      <div className="settings-art-flank settings-art-flank--right">
        <span className="settings-art-code mono">{meta.rightCode}</span>

        {variant === "sources" && (
          <svg
            className="settings-art-svg"
            viewBox="0 0 220 320"
            fill="none"
            shapeRendering="crispEdges"
          >
            {/* Aspect-ratio safe frame guides */}
            <rect x="32" y="34" width="160" height="90" stroke="currentColor" strokeWidth="2" />
            <line x1="32" y1="34" x2="192" y2="124" stroke="currentColor" strokeWidth="1" strokeDasharray="4 6" />
            <line x1="192" y1="34" x2="32" y2="124" stroke="currentColor" strokeWidth="1" strokeDasharray="4 6" />
            <rect x="64" y="52" width="96" height="54" stroke="currentColor" strokeWidth="1" />
            {/* Vertical ruler ticks */}
            {[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10].map((i) => (
              <rect
                key={i}
                x={i % 2 === 0 ? 164 : 174}
                y={156 + i * 14}
                width={i % 2 === 0 ? 28 : 18}
                height="2"
                fill="currentColor"
              />
            ))}
            {/* Corner bracket */}
            <path d="M40 286 V246 H80" stroke="currentColor" strokeWidth="2" />
            <rect x="54" y="260" width="14" height="14" stroke="currentColor" strokeWidth="1.5" />
          </svg>
        )}

        {variant === "audio" && (
          <svg
            className="settings-art-svg"
            viewBox="0 0 220 320"
            fill="none"
            shapeRendering="crispEdges"
          >
            {/* Concentric dB rotary dial blueprint */}
            <rect x="56" y="36" width="120" height="120" stroke="currentColor" strokeWidth="2" />
            <rect x="74" y="54" width="84" height="84" stroke="currentColor" strokeWidth="1.5" strokeDasharray="4 4" />
            <rect x="96" y="76" width="40" height="40" stroke="currentColor" strokeWidth="2" />
            <line x1="116" y1="96" x2="152" y2="60" stroke="currentColor" strokeWidth="2" />
            {/* Patch bay jacks */}
            {[0, 1, 2].map((row) =>
              [0, 1, 2].map((col) => (
                <g key={`${row}-${col}`}>
                  <rect
                    x={68 + col * 38}
                    y={192 + row * 34}
                    width="20"
                    height="20"
                    stroke="currentColor"
                    strokeWidth="1.5"
                  />
                  <rect
                    x={75 + col * 38}
                    y={199 + row * 34}
                    width="6"
                    height="6"
                    fill="currentColor"
                  />
                </g>
              )),
            )}
          </svg>
        )}

        {variant === "settings" && (
          <svg
            className="settings-art-svg"
            viewBox="0 0 220 320"
            fill="none"
            shapeRendering="crispEdges"
          >
            {/* Vertical 1-bit filmstrip sprocket column */}
            <rect x="96" y="18" width="92" height="284" stroke="currentColor" strokeWidth="2" />
            {[0, 1, 2, 3, 4, 5].map((i) => (
              <g key={i}>
                <rect x="104" y={30 + i * 44} width="10" height="12" fill="currentColor" />
                <rect x="170" y={30 + i * 44} width="10" height="12" fill="currentColor" />
                <rect
                  x="122"
                  y={26 + i * 44}
                  width="40"
                  height="28"
                  stroke="currentColor"
                  strokeWidth="1.5"
                />
              </g>
            ))}
            {/* Ring buffer gauge arc bars */}
            <rect x="28" y="80" width="48" height="48" stroke="currentColor" strokeWidth="1.5" />
            <rect x="38" y="90" width="28" height="28" stroke="currentColor" strokeWidth="1" strokeDasharray="3 3" />
            <rect x="48" y="100" width="8" height="8" fill="currentColor" />
            <rect x="28" y="148" width="48" height="4" fill="currentColor" />
            <rect x="40" y="160" width="36" height="4" fill="currentColor" />
            <rect x="28" y="172" width="48" height="4" fill="currentColor" />
          </svg>
        )}
      </div>

      {/* Bottom studio registration footer */}
      <div className="settings-backdrop-footer mono">
        <span>+</span>
        <span>{meta.bottomCode}</span>
        <span>+</span>
      </div>
    </div>
  );
}
