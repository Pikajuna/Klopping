import { FolderOpen, Sliders, Keyboard, Film } from "lucide-react";
import type { KloppingConfig, QualityPreset, VideoCodec } from "../types/klopping";

interface QualityPresetPanelProps {
  config: KloppingConfig;
  onUpdateConfig: (next: KloppingConfig) => void;
  onPickFolder: () => void;
  onOpenFolder: () => void;
}

const PRESETS: Array<{
  preset: QualityPreset;
  title: string;
  spec: string;
  recommended?: boolean;
}> = [
  { preset: { type: "fullHd1080" }, title: "1080p Full HD", spec: "1920 × 1080 · 16 Mbps" },
  {
    preset: { type: "qhd2k" },
    title: "2K QHD",
    spec: "2560 × 1440 · 28 Mbps",
    recommended: true,
  },
  { preset: { type: "uhd4k" }, title: "4K Ultra HD", spec: "3840 × 2160 · 48 Mbps" },
  { preset: { type: "native" }, title: "Native Source", spec: "Matches monitor/game" },
];

const FPS_OPTIONS = [30, 60, 120, 144];
const DURATION_OPTIONS = [
  { secs: 15, label: "15s" },
  { secs: 30, label: "30s" },
  { secs: 60, label: "1m" },
  { secs: 120, label: "2m" },
  { secs: 300, label: "5m" },
];

export function QualityPresetPanel({
  config,
  onUpdateConfig,
  onPickFolder,
  onOpenFolder,
}: QualityPresetPanelProps) {
  const setCodec = (codec: VideoCodec) => onUpdateConfig({ ...config, codec });

  return (
    <div style={{ display: "flex", flexDirection: "column", gap: 20 }}>
      <section
        className="apple-card stl-stagger"
        style={{ ["--stl-index" as string]: 0 }}
        aria-labelledby="quality-heading"
      >
        <div className="section-header">
          <div>
            <h1 id="quality-heading" className="section-title">
              Video Quality &amp; Framerate
            </h1>
            <p className="section-subtitle">
              GPU-scaled NV12 hardware encoding keeps your frame times flat even at 2K 120 FPS or
              4K 60 FPS.
            </p>
          </div>
        </div>

        <div className="choice-grid-4" style={{ marginBottom: 20 }}>
          {PRESETS.map((item) => {
            const active = config.qualityPreset.type === item.preset.type;
            return (
              <button
                key={item.preset.type}
                type="button"
                className="stl-btn choice-card"
                aria-pressed={active}
                onClick={() => onUpdateConfig({ ...config, qualityPreset: item.preset })}
              >
                <div style={{ display: "flex", alignItems: "center", gap: 8, width: "100%" }}>
                  <Film size={17} aria-hidden="true" />
                  <strong style={{ fontSize: 15 }}>{item.title}</strong>
                  {item.recommended && <span className="recommended-pill">Recommended</span>}
                </div>
                <span className="choice-card-meta">{item.spec}</span>
              </button>
            );
          })}
        </div>

        <div style={{ display: "flex", flexWrap: "wrap", gap: 24, alignItems: "flex-start" }}>
          <div>
            <div style={{ fontSize: 13, fontWeight: 650, color: "var(--text-secondary)", marginBottom: 8 }}>
              Framerate
            </div>
            <div className="segmented-control" role="group" aria-label="Framerate">
              {FPS_OPTIONS.map((fps) => (
                <button
                  key={fps}
                  type="button"
                  className="stl-btn seg-btn"
                  aria-pressed={config.fps === fps}
                  onClick={() => onUpdateConfig({ ...config, fps })}
                >
                  {fps} FPS
                </button>
              ))}
            </div>
          </div>

          <div>
            <div style={{ fontSize: 13, fontWeight: 650, color: "var(--text-secondary)", marginBottom: 8 }}>
              Instant Replay Window
            </div>
            <div className="segmented-control" role="group" aria-label="Replay clip duration">
              {DURATION_OPTIONS.map((d) => (
                <button
                  key={d.secs}
                  type="button"
                  className="stl-btn seg-btn"
                  aria-pressed={config.replayDurationSecs === d.secs}
                  onClick={() => onUpdateConfig({ ...config, replayDurationSecs: d.secs })}
                >
                  {d.label}
                </button>
              ))}
            </div>
          </div>
        </div>
      </section>

      <section
        className="apple-card stl-stagger"
        style={{ ["--stl-index" as string]: 1 }}
        aria-labelledby="output-folder-heading"
      >
        <div className="section-header">
          <div>
            <h2 id="output-folder-heading" className="section-title">
              Output Folder &amp; Hotkey
            </h2>
            <p className="section-subtitle">
              Choose where Klopping saves your MP4 clips and customize your global capture shortcut.
            </p>
          </div>
        </div>

        <div style={{ display: "grid", gap: 16 }}>
          <div style={{ display: "flex", gap: 10, flexWrap: "wrap", alignItems: "center" }}>
            <input
              type="text"
              className="apple-input"
              style={{ flex: "1 1 280px" }}
              aria-label="Clips output folder path"
              value={config.outputDir}
              onChange={(e) => onUpdateConfig({ ...config, outputDir: e.target.value })}
            />
            <button type="button" className="stl-btn btn-primary" onClick={onPickFolder}>
              <FolderOpen size={16} aria-hidden="true" />
              <span>Choose Folder</span>
            </button>
            <button type="button" className="stl-btn btn-secondary" onClick={onOpenFolder}>
              <span>Open in Explorer</span>
            </button>
          </div>

          <div style={{ display: "flex", gap: 12, alignItems: "center", flexWrap: "wrap" }}>
            <label
              htmlFor="clip-hotkey-input"
              style={{ display: "inline-flex", alignItems: "center", gap: 8, fontWeight: 600 }}
            >
              <Keyboard size={16} aria-hidden="true" />
              Global Save Hotkey
            </label>
            <input
              id="clip-hotkey-input"
              type="text"
              className="apple-input"
              style={{ maxWidth: 200 }}
              value={config.clipHotkey}
              placeholder="Alt+F10"
              onChange={(e) => onUpdateConfig({ ...config, clipHotkey: e.target.value })}
            />
            <span style={{ fontSize: 12.5, color: "var(--text-secondary)" }}>
              Examples: <code>Alt+F10</code>, <code>Ctrl+Shift+S</code>, <code>F8</code>
            </span>
          </div>

          {/* Progressive Disclosure for Expert Settings (Hick's Law) */}
          <details className="apple-disclosure">
            <summary>
              <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
                <Sliders size={16} aria-hidden="true" />
                Advanced Encoder Settings (Codec, 720p, Custom Bitrate)
              </span>
            </summary>
            <div className="disclosure-body">
              <div style={{ display: "flex", flexWrap: "wrap", gap: 20, alignItems: "center" }}>
                <div>
                  <div style={{ fontSize: 12.5, color: "var(--text-secondary)", marginBottom: 6 }}>
                    Video Codec
                  </div>
                  <div className="segmented-control" role="group" aria-label="Video codec">
                    <button
                      type="button"
                      className="stl-btn seg-btn"
                      aria-pressed={config.codec === "h264"}
                      onClick={() => setCodec("h264")}
                    >
                      H.264 (Universal)
                    </button>
                    <button
                      type="button"
                      className="stl-btn seg-btn"
                      aria-pressed={config.codec === "hevc"}
                      onClick={() => setCodec("hevc")}
                    >
                      HEVC / H.265 (Compact 4K)
                    </button>
                  </div>
                </div>

                <div>
                  <div style={{ fontSize: 12.5, color: "var(--text-secondary)", marginBottom: 6 }}>
                    Compact Preset
                  </div>
                  <button
                    type="button"
                    className={`stl-btn ${config.qualityPreset.type === "hd720" ? "btn-primary" : "btn-secondary"}`}
                    aria-pressed={config.qualityPreset.type === "hd720"}
                    onClick={() =>
                      onUpdateConfig({ ...config, qualityPreset: { type: "hd720" } })
                    }
                  >
                    720p HD (8 Mbps)
                  </button>
                </div>

                <div>
                  <label
                    htmlFor="custom-bitrate"
                    style={{ display: "block", fontSize: 12.5, color: "var(--text-secondary)", marginBottom: 6 }}
                  >
                    Override Bitrate (Mbps, blank = Auto)
                  </label>
                  <input
                    id="custom-bitrate"
                    type="number"
                    min={2}
                    max={150}
                    className="apple-input"
                    style={{ maxWidth: 160 }}
                    placeholder="Auto"
                    value={config.customBitrateKbps ? Math.round(config.customBitrateKbps / 1000) : ""}
                    onChange={(e) => {
                      const raw = e.target.value.trim();
                      onUpdateConfig({
                        ...config,
                        customBitrateKbps: raw ? Number(raw) * 1000 : null,
                      });
                    }}
                  />
                </div>
              </div>
            </div>
          </details>
        </div>
      </section>
    </div>
  );
}
