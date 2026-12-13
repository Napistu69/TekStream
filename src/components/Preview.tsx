import { useEffect, useRef, useState } from "react";
import { MonitorPlay } from "lucide-react";
import { api, isDesktop } from "../lib/api";
import { badges, clock, kbps, streamLabel } from "../lib/studio";
import type { Status } from "../lib/types";

/** The live preview canvas: the newest JPEG from FFmpeg, drawn a few times a second. */
export function Preview({ status, fps, enabled, width, height }: { status: Status | null; fps: number; enabled: boolean; width: number; height: number }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const [hasFrame, setHasFrame] = useState(false);
  useEffect(() => {
    if (!isDesktop || !enabled) { setHasFrame(false); return; }
    let alive = true, busy = false;
    const tick = async () => {
      if (busy || !alive) return;
      busy = true;
      try {
        const buf = await api.previewFrame();
        if (buf && buf.byteLength > 4 && canvas.current) {
          const bmp = await createImageBitmap(new Blob([buf], { type: "image/jpeg" }));
          const c = canvas.current;
          if (c.width !== bmp.width || c.height !== bmp.height) { c.width = bmp.width; c.height = bmp.height; }
          c.getContext("2d")?.drawImage(bmp, 0, 0);
          bmp.close();
          setHasFrame(true);
        }
      } catch { /* the next tick tries again */ }
      busy = false;
    };
    const id = window.setInterval(tick, Math.max(66, 1000 / Math.max(1, fps)));
    void tick();
    return () => { alive = false; window.clearInterval(id); };
  }, [fps, enabled]);
  const b = badges(status);
  const p = status?.progress;
  return (
    <div className="preview glass">
      <div className="pv-stage" style={{ aspectRatio: width + " / " + height }}>
        <canvas ref={canvas} className={"pv-canvas" + (hasFrame ? "" : " hidden")} aria-label="Live preview" />
        {!hasFrame ? (
          <div className="pv-empty">
            <MonitorPlay className="icon big" />
            <span>{enabled ? "Waiting for the first picture..." : "Preview is off (Settings)."}</span>
          </div>
        ) : null}
        <div className="pv-badges">{b.map((x) => <span key={x} className={"badge-big " + x.toLowerCase()}>{x === "REC" ? "● REC" : x}</span>)}</div>
      </div>
      <div className="pv-stats">
        <span className="stat"><b>{status?.recording ? clock(status.recording.elapsedS) : "--:--"}</b><i>recording</i></span>
        <span className="stat"><b>{status?.stream.state === "live" ? clock(status.stream.since_s) : "--:--"}</b><i>live</i></span>
        <span className="stat"><b>{p && status?.encoderRunning ? p.fps.toFixed(0) : "-"}</b><i>FPS</i></span>
        <span className="stat"><b>{p && status?.encoderRunning ? kbps(p.bitrateKbps) : "-"}</b><i>bitrate</i></span>
        <span className="stat"><b>{p ? p.dropFrames : 0}</b><i>dropped</i></span>
        <span className="stat wide"><b>{status ? streamLabel(status.stream) : "Not live"}</b><i>{status?.encoder ? "encoder " + status.encoder : "stream"}{status && status.streamReconnects > 0 ? " · " + status.streamReconnects + " reconnects" : ""}</i></span>
      </div>
    </div>
  );
}
