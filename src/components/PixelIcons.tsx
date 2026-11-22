import type { SVGProps } from "react";

export interface PixelIconProps extends Omit<SVGProps<SVGSVGElement>, "width" | "height"> {
  size?: number;
}

function PixelSvg({ size = 16, children, ...props }: PixelIconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="currentColor"
      shapeRendering="crispEdges"
      aria-hidden="true"
      {...props}
    >
      {children}
    </svg>
  );
}

/** Pixel-grid Klopping diamond-in-square brand mark */
export function PixelLogo({ size = 20, ...props }: PixelIconProps) {
  return (
    <PixelSvg size={size} {...props}>
      {/* Outer diamond */}
      <rect x="7" y="1" width="2" height="1" />
      <rect x="6" y="2" width="1" height="1" />
      <rect x="9" y="2" width="1" height="1" />
      <rect x="5" y="3" width="1" height="1" />
      <rect x="10" y="3" width="1" height="1" />
      <rect x="4" y="4" width="1" height="1" />
      <rect x="11" y="4" width="1" height="1" />
      <rect x="3" y="5" width="1" height="1" />
      <rect x="12" y="5" width="1" height="1" />
      <rect x="2" y="6" width="1" height="1" />
      <rect x="13" y="6" width="1" height="1" />
      <rect x="1" y="7" width="1" height="2" />
      <rect x="14" y="7" width="1" height="2" />
      <rect x="2" y="9" width="1" height="1" />
      <rect x="13" y="9" width="1" height="1" />
      <rect x="3" y="10" width="1" height="1" />
      <rect x="12" y="10" width="1" height="1" />
      <rect x="4" y="11" width="1" height="1" />
      <rect x="11" y="11" width="1" height="1" />
      <rect x="5" y="12" width="1" height="1" />
      <rect x="10" y="12" width="1" height="1" />
      <rect x="6" y="13" width="1" height="1" />
      <rect x="9" y="13" width="1" height="1" />
      <rect x="7" y="14" width="2" height="1" />
      {/* Inner square */}
      <rect x="4" y="4" width="8" height="1" />
      <rect x="4" y="11" width="8" height="1" />
      <rect x="4" y="5" width="1" height="6" />
      <rect x="11" y="5" width="1" height="6" />
      {/* Center diamond */}
      <rect x="7" y="6" width="2" height="1" />
      <rect x="6" y="7" width="4" height="2" />
      <rect x="7" y="9" width="2" height="1" />
    </PixelSvg>
  );
}

export function PixelMinus(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="3" y="7" width="10" height="2" />
    </PixelSvg>
  );
}

export function PixelSquare(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="3" y="3" width="10" height="2" />
      <rect x="3" y="11" width="10" height="2" />
      <rect x="3" y="5" width="2" height="6" />
      <rect x="11" y="5" width="2" height="6" />
    </PixelSvg>
  );
}

export function PixelClose(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="3" y="3" width="2" height="2" />
      <rect x="5" y="5" width="2" height="2" />
      <rect x="7" y="7" width="2" height="2" />
      <rect x="9" y="9" width="2" height="2" />
      <rect x="11" y="11" width="2" height="2" />
      <rect x="11" y="3" width="2" height="2" />
      <rect x="9" y="5" width="2" height="2" />
      <rect x="5" y="9" width="2" height="2" />
      <rect x="3" y="11" width="2" height="2" />
    </PixelSvg>
  );
}

export function PixelSun(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="7" y="1" width="2" height="2" />
      <rect x="7" y="13" width="2" height="2" />
      <rect x="1" y="7" width="2" height="2" />
      <rect x="13" y="7" width="2" height="2" />
      <rect x="3" y="3" width="2" height="2" />
      <rect x="11" y="3" width="2" height="2" />
      <rect x="3" y="11" width="2" height="2" />
      <rect x="11" y="11" width="2" height="2" />
      <rect x="6" y="5" width="4" height="6" />
      <rect x="5" y="6" width="6" height="4" />
    </PixelSvg>
  );
}

export function PixelMoon(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="6" y="2" width="4" height="2" />
      <rect x="4" y="4" width="3" height="2" />
      <rect x="3" y="6" width="3" height="4" />
      <rect x="4" y="10" width="4" height="2" />
      <rect x="6" y="12" width="6" height="2" />
      <rect x="11" y="10" width="2" height="2" />
    </PixelSvg>
  );
}

export function PixelPlay(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="4" y="2" width="2" height="12" />
      <rect x="6" y="3" width="2" height="10" />
      <rect x="8" y="4" width="2" height="8" />
      <rect x="10" y="6" width="2" height="4" />
      <rect x="12" y="7" width="1" height="2" />
    </PixelSvg>
  );
}

export function PixelStop(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="3" y="3" width="10" height="10" />
    </PixelSvg>
  );
}

export function PixelClapper(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      {/* Top slate bar with diagonal stripes */}
      <rect x="2" y="2" width="12" height="3" />
      {/* Body */}
      <rect x="2" y="6" width="12" height="8" />
      {/* Cutout details using opacity */}
      <rect x="4" y="2" width="2" height="3" fill="var(--accent-contrast, #000)" />
      <rect x="8" y="2" width="2" height="3" fill="var(--accent-contrast, #000)" />
      <rect x="4" y="8" width="8" height="4" fill="var(--accent-contrast, #000)" />
      <rect x="6" y="9" width="4" height="2" />
    </PixelSvg>
  );
}

export function PixelFilm(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="2" y="2" width="12" height="2" />
      <rect x="2" y="12" width="12" height="2" />
      <rect x="2" y="4" width="2" height="8" />
      <rect x="12" y="4" width="2" height="8" />
      <rect x="5" y="4" width="1" height="2" />
      <rect x="10" y="4" width="1" height="2" />
      <rect x="5" y="10" width="1" height="2" />
      <rect x="10" y="10" width="1" height="2" />
      <rect x="6" y="7" width="4" height="2" />
    </PixelSvg>
  );
}

export function PixelFolder(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="1" y="3" width="6" height="2" />
      <rect x="1" y="5" width="14" height="2" />
      <rect x="1" y="7" width="2" height="6" />
      <rect x="13" y="7" width="2" height="6" />
      <rect x="1" y="12" width="14" height="2" />
    </PixelSvg>
  );
}

export function PixelTrash(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="5" y="2" width="6" height="2" />
      <rect x="2" y="4" width="12" height="2" />
      <rect x="3" y="6" width="2" height="8" />
      <rect x="11" y="6" width="2" height="8" />
      <rect x="5" y="12" width="6" height="2" />
      <rect x="6" y="7" width="1" height="4" />
      <rect x="9" y="7" width="1" height="4" />
    </PixelSvg>
  );
}

export function PixelRefresh(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="5" y="2" width="6" height="2" />
      <rect x="11" y="3" width="2" height="4" />
      <rect x="9" y="5" width="5" height="2" />
      <rect x="3" y="4" width="2" height="4" />
      <rect x="3" y="9" width="2" height="4" />
      <rect x="2" y="9" width="5" height="2" />
      <rect x="5" y="12" width="6" height="2" />
      <rect x="11" y="9" width="2" height="3" />
    </PixelSvg>
  );
}

export function PixelExternal(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="9" y="2" width="5" height="2" />
      <rect x="12" y="4" width="2" height="3" />
      <rect x="10" y="4" width="2" height="2" />
      <rect x="8" y="6" width="2" height="2" />
      <rect x="6" y="8" width="2" height="2" />
      <rect x="2" y="4" width="5" height="2" />
      <rect x="2" y="6" width="2" height="8" />
      <rect x="4" y="12" width="8" height="2" />
      <rect x="10" y="9" width="2" height="3" />
    </PixelSvg>
  );
}

export function PixelMonitor(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="1" y="2" width="14" height="2" />
      <rect x="1" y="4" width="2" height="7" />
      <rect x="13" y="4" width="2" height="7" />
      <rect x="1" y="10" width="14" height="2" />
      <rect x="7" y="12" width="2" height="2" />
      <rect x="4" y="13" width="8" height="2" />
    </PixelSvg>
  );
}

export function PixelWindow(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="1" y="2" width="14" height="3" />
      <rect x="1" y="5" width="2" height="9" />
      <rect x="13" y="5" width="2" height="9" />
      <rect x="1" y="12" width="14" height="2" />
      <rect x="4" y="7" width="3" height="2" />
      <rect x="4" y="10" width="8" height="1" />
    </PixelSvg>
  );
}

export function PixelCheck(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="2" y="8" width="2" height="2" />
      <rect x="4" y="10" width="2" height="2" />
      <rect x="6" y="11" width="2" height="2" />
      <rect x="8" y="9" width="2" height="2" />
      <rect x="10" y="7" width="2" height="2" />
      <rect x="12" y="5" width="2" height="2" />
    </PixelSvg>
  );
}

export function PixelZap(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="8" y="1" width="3" height="2" />
      <rect x="6" y="3" width="3" height="2" />
      <rect x="4" y="5" width="4" height="2" />
      <rect x="3" y="7" width="10" height="2" />
      <rect x="8" y="9" width="4" height="2" />
      <rect x="7" y="11" width="3" height="2" />
      <rect x="5" y="13" width="3" height="2" />
    </PixelSvg>
  );
}

export function PixelHeadphones(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="4" y="2" width="8" height="2" />
      <rect x="2" y="4" width="2" height="5" />
      <rect x="12" y="4" width="2" height="5" />
      <rect x="2" y="8" width="4" height="6" />
      <rect x="10" y="8" width="4" height="6" />
    </PixelSvg>
  );
}

export function PixelMic(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="6" y="1" width="4" height="7" />
      <rect x="5" y="2" width="6" height="5" />
      <rect x="3" y="6" width="2" height="4" />
      <rect x="11" y="6" width="2" height="4" />
      <rect x="5" y="9" width="6" height="2" />
      <rect x="7" y="11" width="2" height="3" />
      <rect x="4" y="13" width="8" height="2" />
    </PixelSvg>
  );
}

export function PixelVolumeOn(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="2" y="6" width="3" height="4" />
      <rect x="5" y="4" width="2" height="8" />
      <rect x="7" y="2" width="2" height="12" />
      <rect x="11" y="5" width="1" height="6" />
      <rect x="13" y="3" width="2" height="10" />
    </PixelSvg>
  );
}

export function PixelVolumeOff(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="2" y="6" width="3" height="4" />
      <rect x="5" y="4" width="2" height="8" />
      <rect x="7" y="2" width="2" height="12" />
      <rect x="10" y="5" width="2" height="2" />
      <rect x="12" y="7" width="2" height="2" />
      <rect x="14" y="9" width="1" height="2" />
      <rect x="14" y="5" width="1" height="2" />
      <rect x="10" y="9" width="2" height="2" />
    </PixelSvg>
  );
}

export function PixelAlert(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="7" y="1" width="2" height="2" />
      <rect x="5" y="3" width="6" height="2" />
      <rect x="4" y="5" width="2" height="3" />
      <rect x="10" y="5" width="2" height="3" />
      <rect x="2" y="8" width="2" height="4" />
      <rect x="12" y="8" width="2" height="4" />
      <rect x="1" y="12" width="14" height="2" />
      <rect x="7" y="6" width="2" height="4" />
      <rect x="7" y="11" width="2" height="1" />
    </PixelSvg>
  );
}

export function PixelInfo(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="4" y="1" width="8" height="2" />
      <rect x="2" y="3" width="2" height="10" />
      <rect x="12" y="3" width="2" height="10" />
      <rect x="4" y="13" width="8" height="2" />
      <rect x="7" y="4" width="2" height="2" />
      <rect x="7" y="7" width="2" height="5" />
    </PixelSvg>
  );
}

export function PixelCheckCircle(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="4" y="1" width="8" height="2" />
      <rect x="2" y="3" width="2" height="10" />
      <rect x="12" y="3" width="2" height="10" />
      <rect x="4" y="13" width="8" height="2" />
      <rect x="5" y="8" width="1" height="2" />
      <rect x="6" y="9" width="1" height="2" />
      <rect x="7" y="8" width="1" height="2" />
      <rect x="8" y="7" width="1" height="2" />
      <rect x="9" y="6" width="1" height="2" />
      <rect x="10" y="5" width="1" height="2" />
    </PixelSvg>
  );
}

export function PixelReset(props: PixelIconProps) {
  return (
    <PixelSvg {...props}>
      <rect x="3" y="3" width="2" height="5" />
      <rect x="3" y="6" width="5" height="2" />
      <rect x="5" y="3" width="7" height="2" />
      <rect x="11" y="5" width="2" height="6" />
      <rect x="5" y="11" width="7" height="2" />
    </PixelSvg>
  );
}
