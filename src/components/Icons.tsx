import type { SVGProps } from "react";

export interface IconProps extends Omit<SVGProps<SVGSVGElement>, "width" | "height"> {
  size?: number;
}

/** Outline icon: square ends and sharp corners, to match the logo. */
function Line({ size = 16, children, ...props }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="none"
      stroke="currentColor"
      strokeWidth={1.6}
      strokeLinecap="square"
      strokeLinejoin="miter"
      aria-hidden="true"
      {...props}
    >
      {children}
    </svg>
  );
}

function Solid({ size = 16, children, ...props }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 16 16"
      fill="currentColor"
      aria-hidden="true"
      {...props}
    >
      {children}
    </svg>
  );
}

/** Brand mark: a block K cut out of a square with two chamfered corners. */
export function IconLogo({ size = 24, ...props }: IconProps) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="4 4 56 56"
      fill="currentColor"
      shapeRendering="geometricPrecision"
      aria-hidden="true"
      {...props}
    >
      <path
        fillRule="evenodd"
        clipRule="evenodd"
        d="M16 4H60V48L48 60H4V16ZM16.5 16.5H27V28.75L39.25 16.5H47.5V22.25L37.75 32L47.5 41.75V47.5H39.25L27 35.25V47.5H16.5Z"
      />
    </svg>
  );
}

export function IconMinus(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M3 8h10" />
    </Line>
  );
}

export function IconSquare(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M3 3h10v10H3z" />
    </Line>
  );
}

export function IconClose(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M3.5 3.5l9 9M12.5 3.5l-9 9" />
    </Line>
  );
}

export function IconSun(props: IconProps) {
  return (
    <Line {...props}>
      <circle cx="8" cy="8" r="2.8" />
      <path d="M8 1.6v.8M8 13.6v.8M1.6 8h.8M13.6 8h.8M3.5 3.5l.5.5M12 12l.5.5M12.5 3.5l-.5.5M4 12l-.5.5" />
    </Line>
  );
}

export function IconMoon(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M13.2 9.6A5.8 5.8 0 0 1 6.4 2.8a5.6 5.6 0 1 0 6.8 6.8z" />
    </Line>
  );
}

export function IconPlay(props: IconProps) {
  return (
    <Solid {...props}>
      <path d="M4 2l10 6-10 6z" />
    </Solid>
  );
}

export function IconPause(props: IconProps) {
  return (
    <Solid {...props}>
      <path d="M3 2h3.6v12H3zM9.4 2H13v12H9.4z" />
    </Solid>
  );
}

export function IconStop(props: IconProps) {
  return (
    <Solid {...props}>
      <path d="M3 3h10v10H3z" />
    </Solid>
  );
}

export function IconFolder(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M1.8 3h4.4l1.6 2h6.4v8H1.8z" />
    </Line>
  );
}

export function IconTrash(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M2.4 4.2h11.2M5.8 4V2h4.4v2M3.8 4.4l.6 9.6h7.2l.6-9.6" />
    </Line>
  );
}

export function IconRefresh(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M13 8a5 5 0 1 1-1.6-3.7M13 2v3h-3" />
    </Line>
  );
}

export function IconExternal(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M9.4 2.4h4.2v4.2M13.2 2.8L7.6 8.4M6.4 3.4H2.4v10.2h10.2v-4" />
    </Line>
  );
}

export function IconMonitor(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M1.8 2.6h12.4v8H1.8zM8 10.8v2.6M5 13.6h6" />
    </Line>
  );
}

export function IconWindow(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M1.8 2.6h12.4v10.8H1.8zM2 5.8h12" />
    </Line>
  );
}

export function IconCheck(props: IconProps) {
  return (
    <Line {...props} strokeWidth={2.2}>
      <path d="M3 8.4l3.4 3.4L13 5" />
    </Line>
  );
}

export function IconZap(props: IconProps) {
  return (
    <Solid {...props}>
      <path d="M9.6 1L2.8 9.2h4L6 15l7.2-8.4H9z" />
    </Solid>
  );
}

export function IconHeadphones(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M2.4 9V7.6a5.6 5.6 0 0 1 11.2 0V9M2.4 9h2.4v4.4H2.4zM11.2 9h2.4v4.4h-2.4z" />
    </Line>
  );
}

export function IconMic(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M6 1.8h4v6.4H6zM3.4 7.4a4.6 4.6 0 0 0 9.2 0M8 12v2.2" />
    </Line>
  );
}

export function IconVolumeOn(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M2 6h2.4L8 3v10l-3.6-3H2zM10.8 6a3 3 0 0 1 0 4M12.8 4a6 6 0 0 1 0 8" />
    </Line>
  );
}

export function IconVolumeOff(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M2 6h2.4L8 3v10l-3.6-3H2zM11 6.4l3.2 3.2M14.2 6.4L11 9.6" />
    </Line>
  );
}

export function IconAlert(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M8 2.2l6.2 11.2H1.8zM8 6.6v2.8M8 11.4v.1" />
    </Line>
  );
}

export function IconInfo(props: IconProps) {
  return (
    <Line {...props}>
      <circle cx="8" cy="8" r="6" />
      <path d="M8 7.6v3M8 5.2v.1" />
    </Line>
  );
}

export function IconCheckCircle(props: IconProps) {
  return (
    <Line {...props}>
      <circle cx="8" cy="8" r="6" />
      <path d="M5.4 8.2l1.9 1.9 3.4-3.6" />
    </Line>
  );
}

export function IconReset(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M3 8a5 5 0 1 0 1.6-3.7M3 2v3h3" />
    </Line>
  );
}

export function IconLoop(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M2.4 7.4V4.6h10.4M10.8 2.4L13 4.6l-2.2 2.2M13.6 8.6v2.8H3.2M5.2 13.6L3 11.4l2.2-2.2" />
    </Line>
  );
}

/** Mixer faders. */
export function IconTracks(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M3.4 2.4v11.2M8 2.4v11.2M12.6 2.4v11.2M2 5.6h2.8M6.6 10.4h2.8M11.2 6.6H14" />
    </Line>
  );
}

export function IconTrim(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M5.4 2.6H2.6v10.8h2.8M10.6 2.6h2.8v10.8h-2.8M8 5.4v5.2" />
    </Line>
  );
}

const STAR = "M8 1.8l1.9 3.9 4.3.6-3.1 3 .7 4.3L8 11.6l-3.8 2 .7-4.3-3.1-3 4.3-.6z";

export function IconStar({ filled, ...props }: IconProps & { filled?: boolean }) {
  return (
    <Line {...props} strokeWidth={1.4}>
      <path d={STAR} fill={filled ? "currentColor" : "none"} />
    </Line>
  );
}

export function IconMore(props: IconProps) {
  return (
    <Solid {...props}>
      <path d="M2 7h2.4v2.4H2zM6.8 7h2.4v2.4H6.8zM11.6 7H14v2.4h-2.4z" />
    </Solid>
  );
}

export function IconShare(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M8 9.8V2.4M4.8 5L8 1.8 11.2 5M2.6 9v4.6h10.8V9" />
    </Line>
  );
}

export function IconPencil(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M2.6 13.4l.6-3 7.4-7.4 2.4 2.4-7.4 7.4z" />
    </Line>
  );
}

export function IconGrid(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M2.5 2.5h4v4h-4zM9.5 2.5h4v4h-4zM2.5 9.5h4v4h-4zM9.5 9.5h4v4h-4z" />
    </Line>
  );
}

export function IconFullscreen(props: IconProps) {
  return (
    <Line {...props}>
      <path d="M2.6 6V2.6H6M10 2.6h3.4V6M13.4 10v3.4H10M6 13.4H2.6V10" />
    </Line>
  );
}
