import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { RefObject } from "react";
import { api } from "../lib/tauri";
import type { AudioTrackMixSpec, ClipAudioAnalysis, ClipAudioTrackAnalysis } from "../types/klopping";

export interface TrackMixState {
  trackIndex: number;
  volume: number; // 0.0..=2.0
  muted: boolean;
  solo: boolean;
}

interface AudioTrackNode {
  trackIndex: number;
  el: HTMLAudioElement;
  gainNode: GainNode | null;
}

function defaultMutedForTrack(track: ClipAudioTrackAnalysis, totalTracks: number): boolean {
  // When a clip has both Track 0 (Master) and separate source tracks, mute Master by default
  // so playback does not double audio; the user can unmute or solo Master to compare.
  return totalTracks > 1 && track.isMaster;
}

export interface ClipAudioEngine {
  analysis: ClipAudioAnalysis | null;
  loading: boolean;
  error: string | null;
  mixStates: TrackMixState[];
  anySolo: boolean;
  isMixModified: boolean;
  usingMultiTrackAudio: boolean;
  previewMuted: boolean;
  setPreviewMuted: (muted: boolean) => void;
  /** Player volume, 0..1. Only affects listening, never saved clips. */
  previewVolume: number;
  setPreviewVolume: (volume: number) => void;
  setTrackVolume: (trackIndex: number, volume: number) => void;
  toggleTrackMute: (trackIndex: number) => void;
  toggleTrackSolo: (trackIndex: number) => void;
  resetMix: () => void;
  isTrackAudible: (trackIndex: number) => boolean;
  mixSpecs: AudioTrackMixSpec[];
  releaseAudio: () => void;
}

const VOLUME_KEY = "player-volume";
/** Wait this long before analyzing, so clicking through clips does not queue up work. */
const ANALYZE_DELAY_MS = 200;
/** How often playing tracks are checked for drift against the video. */
const SYNC_INTERVAL_MS = 200;
/** Drift allowed while playing; smaller corrections would be heard more than the drift. */
const DRIFT_TOLERANCE_SECS = 0.08;
/** Drift allowed when tracks start, where a correction is not heard. */
const START_TOLERANCE_SECS = 0.02;

function readStoredVolume(): number {
  try {
    const raw = window.localStorage.getItem(VOLUME_KEY);
    const v = raw === null ? 1 : Number(raw);
    return Number.isFinite(v) ? Math.max(0, Math.min(1, v)) : 1;
  } catch {
    return 1;
  }
}

export function useClipAudioEngine(
  clipPath: string | null,
  videoRef: RefObject<HTMLVideoElement | null>,
): ClipAudioEngine {
  const [analysis, setAnalysis] = useState<ClipAudioAnalysis | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [mixStates, setMixStates] = useState<TrackMixState[]>([]);
  const [previewMuted, setPreviewMuted] = useState(false);
  const [previewVolume, setVolumeState] = useState(readStoredVolume);
  const [usingMultiTrackAudio, setUsingMultiTrackAudio] = useState(false);

  const audioCtxRef = useRef<AudioContext | null>(null);
  const nodesRef = useRef<AudioTrackNode[]>([]);

  const teardownNodes = useCallback(() => {
    for (const node of nodesRef.current) {
      try {
        node.el.pause();
        node.el.removeAttribute("src");
        node.el.load();
      } catch {
        // Ignore cleanup errors
      }
      try {
        node.gainNode?.disconnect();
      } catch {
        // Ignore disconnect errors
      }
    }
    nodesRef.current = [];
    setUsingMultiTrackAudio(false);
  }, []);

  // Load clip audio track metadata, waveforms, and cached .m4a previews whenever the selected clip changes.
  useEffect(() => {
    teardownNodes();
    setAnalysis(null);
    setMixStates([]);
    setError(null);

    if (!clipPath) {
      setLoading(false);
      return;
    }

    let live = true;
    setLoading(true);
    const timer = window.setTimeout(() => {
      api
        .analyzeClipAudio(clipPath)
        .then((res) => {
          if (!live) return;
          setAnalysis(res);
          setMixStates(
            res.tracks.map((t) => ({
              trackIndex: t.index,
              volume: 1.0,
              muted: defaultMutedForTrack(t, res.tracks.length),
              solo: false,
            })),
          );
          setLoading(false);
        })
        .catch((err) => {
          if (!live) return;
          setError(String(err));
          setLoading(false);
        });
    }, ANALYZE_DELAY_MS);

    return () => {
      live = false;
      window.clearTimeout(timer);
    };
  }, [clipPath, teardownNodes]);

  // Build synchronized <audio> + Web Audio GainNode graph once analysis provides preview paths.
  useEffect(() => {
    teardownNodes();
    if (!analysis || analysis.tracks.length === 0) return;

    const tracksWithPreview = analysis.tracks.filter((t) => Boolean(t.previewPath));
    if (tracksWithPreview.length === 0) return;

    let ctx = audioCtxRef.current;
    if (!ctx) {
      try {
        const AudioCtx = window.AudioContext || (window as unknown as { webkitAudioContext: typeof AudioContext }).webkitAudioContext;
        if (AudioCtx) {
          ctx = new AudioCtx();
          audioCtxRef.current = ctx;
        }
      } catch {
        ctx = null;
      }
    }

    const built: AudioTrackNode[] = [];
    for (const track of tracksWithPreview) {
      const el = document.createElement("audio");
      el.crossOrigin = "anonymous";
      el.preload = "auto";
      el.src = api.clipMediaUrl(track.previewPath!);

      let gainNode: GainNode | null = null;
      if (ctx) {
        try {
          const source = ctx.createMediaElementSource(el);
          gainNode = ctx.createGain();
          source.connect(gainNode);
          gainNode.connect(ctx.destination);
        } catch {
          gainNode = null;
        }
      }

      built.push({ trackIndex: track.index, el, gainNode });
    }

    nodesRef.current = built;
    setUsingMultiTrackAudio(built.length > 0);

    // If the video is already playing when audio tracks finish loading, hand off smoothly.
    const video = videoRef.current;
    if (video && built.length > 0) {
      video.muted = true;
      if (!video.paused) {
        void ctx?.resume();
        const t = video.currentTime;
        for (const n of built) {
          try {
            n.el.currentTime = t;
            void n.el.play().catch(() => {});
          } catch {
            // Ignore initial seek race
          }
        }
      }
    }

    return () => {
      teardownNodes();
    };
  }, [analysis, teardownNodes, videoRef]);

  // Close AudioContext only on unmount.
  useEffect(() => {
    return () => {
      teardownNodes();
      if (audioCtxRef.current) {
        void audioCtxRef.current.close().catch(() => {});
        audioCtxRef.current = null;
      }
    };
  }, [teardownNodes]);

  const anySolo = useMemo(() => mixStates.some((s) => s.solo), [mixStates]);

  const isTrackAudible = useCallback(
    (trackIndex: number) => {
      if (previewMuted) return false;
      const st = mixStates.find((s) => s.trackIndex === trackIndex);
      if (!st) return false;
      return anySolo ? st.solo : !st.muted;
    },
    [anySolo, mixStates, previewMuted],
  );

  // Apply live gain/mute/solo changes immediately (< 10ms) to GainNodes (or native audio fallback).
  useEffect(() => {
    const video = videoRef.current;
    if (video) {
      video.muted = usingMultiTrackAudio ? true : previewMuted;
      video.volume = previewVolume;
    }

    const ctx = audioCtxRef.current;
    for (const node of nodesRef.current) {
      const st = mixStates.find((s) => s.trackIndex === node.trackIndex);
      const active = !previewMuted && (st ? (anySolo ? st.solo : !st.muted) : false);
      const targetGain = active && st ? Math.max(0, Math.min(2, st.volume)) * previewVolume : 0;

      if (node.gainNode && ctx) {
        node.el.muted = false;
        node.el.volume = 1;
        node.gainNode.gain.setTargetAtTime(targetGain, ctx.currentTime, 0.008);
      } else {
        node.el.muted = targetGain <= 0.0001;
        node.el.volume = Math.min(1, targetGain);
      }
    }
  }, [anySolo, clipPath, mixStates, previewMuted, previewVolume, usingMultiTrackAudio, videoRef]);

  // Keep <audio> track elements tightly locked to the <video> clock.
  useEffect(() => {
    const video = videoRef.current;
    if (!video || !usingMultiTrackAudio) return;

    let syncTimer = 0;

    // False while the picture waits for a seek or for data. Its clock stands still then, so
    // tracks left playing would be pulled back to the same moment over and over.
    const isAdvancing = () =>
      !video.paused &&
      !video.ended &&
      !video.seeking &&
      video.readyState >= HTMLMediaElement.HAVE_FUTURE_DATA;

    const syncTimes = (tolerance: number) => {
      const t = video.currentTime;
      for (const { el } of nodesRef.current) {
        // A track that is still seeking reports its target; correcting it restarts the seek.
        if (el.seeking) continue;
        const dur = el.duration;
        const clamped = Number.isFinite(dur) ? Math.min(t, Math.max(0, dur - 0.02)) : t;
        if (Math.abs(el.currentTime - clamped) > tolerance) {
          try {
            el.currentTime = clamped;
          } catch {
            // Ignore seek before metadata loaded
          }
        }
      }
    };

    const pauseTracks = () => {
      for (const node of nodesRef.current) node.el.pause();
    };

    const follow = (tolerance: number) => {
      if (!isAdvancing()) {
        pauseTracks();
        return;
      }
      syncTimes(tolerance);
      for (const { el } of nodesRef.current) {
        // Playing a finished track would restart it from the beginning.
        const finished = el.ended && video.currentTime >= el.duration - 0.02;
        if (el.paused && !finished) void el.play().catch(() => {});
      }
    };

    const onAdvance = () => follow(START_TOLERANCE_SECS);

    const onPlay = () => {
      if (audioCtxRef.current?.state === "suspended") {
        void audioCtxRef.current.resume();
      }
      onRateChange();
      onAdvance();
      window.clearInterval(syncTimer);
      syncTimer = window.setInterval(() => follow(DRIFT_TOLERANCE_SECS), SYNC_INTERVAL_MS);
    };

    const onPauseOrEnded = () => {
      window.clearInterval(syncTimer);
      pauseTracks();
    };

    const onSeeked = () => {
      // Cue the tracks even when paused, so pressing play starts them without a delay.
      if (!video.seeking) syncTimes(START_TOLERANCE_SECS);
      onAdvance();
    };

    const onRateChange = () => {
      for (const node of nodesRef.current) {
        node.el.playbackRate = video.playbackRate;
      }
    };

    video.addEventListener("play", onPlay);
    video.addEventListener("playing", onAdvance);
    video.addEventListener("pause", onPauseOrEnded);
    video.addEventListener("ended", onPauseOrEnded);
    video.addEventListener("seeking", pauseTracks);
    video.addEventListener("waiting", pauseTracks);
    video.addEventListener("seeked", onSeeked);
    video.addEventListener("ratechange", onRateChange);
    if (!video.paused && !video.ended) onPlay();

    return () => {
      window.clearInterval(syncTimer);
      video.removeEventListener("play", onPlay);
      video.removeEventListener("playing", onAdvance);
      video.removeEventListener("pause", onPauseOrEnded);
      video.removeEventListener("ended", onPauseOrEnded);
      video.removeEventListener("seeking", pauseTracks);
      video.removeEventListener("waiting", pauseTracks);
      video.removeEventListener("seeked", onSeeked);
      video.removeEventListener("ratechange", onRateChange);
    };
  }, [usingMultiTrackAudio, videoRef, clipPath]);

  const setPreviewVolume = useCallback((volume: number) => {
    const clamped = Math.max(0, Math.min(1, volume));
    setVolumeState(clamped);
    setPreviewMuted(clamped === 0);
    try {
      window.localStorage.setItem(VOLUME_KEY, String(clamped));
    } catch {
      // The volume still applies for this session
    }
  }, []);

  const setTrackVolume = useCallback((trackIndex: number, volume: number) => {
    const clamped = Math.max(0, Math.min(2, volume));
    setMixStates((prev) =>
      prev.map((s) => (s.trackIndex === trackIndex ? { ...s, volume: clamped } : s)),
    );
  }, []);

  const toggleTrackMute = useCallback((trackIndex: number) => {
    setMixStates((prev) =>
      prev.map((s) => {
        if (s.trackIndex !== trackIndex) return s;
        const nextMuted = !s.muted;
        return {
          ...s,
          muted: nextMuted,
          // Muting a soloed track clears its solo so it silences immediately.
          solo: nextMuted ? false : s.solo,
        };
      }),
    );
  }, []);

  const toggleTrackSolo = useCallback((trackIndex: number) => {
    setMixStates((prev) =>
      prev.map((s) => (s.trackIndex === trackIndex ? { ...s, solo: !s.solo } : s)),
    );
  }, []);

  const resetMix = useCallback(() => {
    if (!analysis) return;
    setMixStates(
      analysis.tracks.map((t) => ({
        trackIndex: t.index,
        volume: 1.0,
        muted: defaultMutedForTrack(t, analysis.tracks.length),
        solo: false,
      })),
    );
  }, [analysis]);

  const isMixModified = useMemo(() => {
    if (!analysis || mixStates.length === 0) return false;
    return analysis.tracks.some((t) => {
      const st = mixStates.find((s) => s.trackIndex === t.index);
      if (!st) return false;
      const defMuted = defaultMutedForTrack(t, analysis.tracks.length);
      return Math.abs(st.volume - 1.0) > 0.005 || st.solo || st.muted !== defMuted;
    });
  }, [analysis, mixStates]);

  const mixSpecs = useMemo<AudioTrackMixSpec[]>(
    () =>
      mixStates.map((s) => ({
        trackIndex: s.trackIndex,
        volume: s.volume,
        muted: s.muted,
        solo: s.solo,
      })),
    [mixStates],
  );

  return {
    analysis,
    loading,
    error,
    mixStates,
    anySolo,
    isMixModified,
    usingMultiTrackAudio,
    previewMuted,
    setPreviewMuted,
    previewVolume,
    setPreviewVolume,
    setTrackVolume,
    toggleTrackMute,
    toggleTrackSolo,
    resetMix,
    isTrackAudible,
    mixSpecs,
    releaseAudio: teardownNodes,
  };
}
