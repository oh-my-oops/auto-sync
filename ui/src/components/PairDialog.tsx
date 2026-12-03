// Pairing dialogs: incoming request (compare code, accept/reject) and our own
// outgoing request (compare code, confirm, wait for the other side).
// Both users must agree before either device trusts the other. Req 3.1–3.3, 10.3.
import { useEffect, useState, type ReactNode } from "react";
import { Check, X } from "lucide-react";
import { api, errorText, onCoreEvent, type PairSession, type Platform } from "../api";
import { dismissPairRequest } from "../lib/state";
import { DeviceIcon, useApp } from "./ui";

const PAIR_SECONDS = 60;

/** Dialog shell: dark scrim, Escape closes. */
export function Modal({ label, onClose, children }: { label: string; onClose: () => void; children: ReactNode }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="scrim" onMouseDown={(e) => e.target === e.currentTarget && onClose()}>
      <div className="dialog" role="dialog" aria-modal="true" aria-label={label}>
        {children}
      </div>
    </div>
  );
}

function useCountdown(seconds: number, onEnd: () => void): number {
  const [left, setLeft] = useState(seconds);
  useEffect(() => {
    const started = Date.now();
    const t = window.setInterval(() => {
      const l = Math.max(0, seconds - Math.floor((Date.now() - started) / 1000));
      setLeft(l);
      if (l === 0) {
        window.clearInterval(t);
        onEnd();
      }
    }, 250);
    return () => window.clearInterval(t);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [seconds]);
  return left;
}

function Digits({ code }: { code: string }) {
  const d = code.padStart(6, "0").split("");
  return (
    <div className="digits num" aria-label={"Mã " + code}>
      {d.slice(0, 3).map((c, i) => (
        <span key={i}>{c}</span>
      ))}
      <span className="gap" />
      {d.slice(3).map((c, i) => (
        <span key={i + 3}>{c}</span>
      ))}
    </div>
  );
}

function Countdown({ left }: { left: number }) {
  const C = 50.3; // 2πr, r = 8
  return (
    <div className="countdown">
      <svg className="ringsvg" viewBox="0 0 20 20" aria-hidden>
        <circle cx="10" cy="10" r="8" fill="none" stroke="rgba(148,163,184,.2)" strokeWidth="2.5" />
        <circle
          cx="10" cy="10" r="8" fill="none" stroke="#fbbf24" strokeWidth="2.5" strokeLinecap="round"
          strokeDasharray={C} strokeDashoffset={C * (1 - left / PAIR_SECONDS)}
        />
      </svg>
      Tự hủy sau <b className="num" style={{ color: "var(--fg-2)" }}>{left}</b> giây
    </div>
  );
}

function Pairs({ them }: { them: Platform }) {
  const { state } = useApp();
  return (
    <div className="pairs">
      <DeviceIcon platform={them} />
      <div className="link" />
      <DeviceIcon platform={state.me?.platform ?? "unknown"} />
    </div>
  );
}

/** Incoming request from another device. */
function IncomingDialog({ session, name, platform, code }: { session: string; name: string; platform: Platform; code: string }) {
  const { setState, warn } = useApp();
  const close = () => setState((s) => dismissPairRequest(s, session));
  const answer = async (accept: boolean) => {
    try {
      await api.respondPair(session, accept);
    } catch (e) {
      warn("Không trả lời được yêu cầu ghép đôi: " + errorText(e));
    }
    close();
  };
  const left = useCountdown(PAIR_SECONDS, close);
  return (
    <Modal label="Yêu cầu ghép đôi" onClose={() => void answer(false)}>
      <Pairs them={platform} />
      <div style={{ fontSize: 17, fontWeight: 600 }}>{name} muốn ghép đôi</div>
      <div className="muted small">Kiểm tra máy kia đang hiện đúng mã này</div>
      <Digits code={code} />
      <Countdown left={left} />
      <div className="act">
        <button className="btn" onClick={() => void answer(false)}>
          Từ chối
        </button>
        <button className="btn primary" autoFocus onClick={() => void answer(true)}>
          <Check size={18} />
          Mã khớp, đồng ý
        </button>
      </div>
    </Modal>
  );
}

/** Shows the first waiting incoming request, on any screen. Mount once in App. */
export function PairRequests() {
  const { state } = useApp();
  const r = state.pairRequests[0];
  if (!r) return null;
  return <IncomingDialog key={r.session} session={r.session} name={r.peer.name} platform={r.peer.platform} code={r.code} />;
}

/** Our request to another device: compare the code, confirm, wait for its answer. */
export function OutgoingPairDialog({ session, onClose }: { session: PairSession; onClose: () => void }) {
  const { refresh, warn } = useApp();
  const [result, setResult] = useState<"confirm" | "wait" | "ok" | "fail">(session.verified ? "wait" : "confirm");
  const open = result === "confirm" || result === "wait";
  const left = useCountdown(PAIR_SECONDS + 5, () => setResult((r) => (r === "confirm" || r === "wait" ? "fail" : r)));

  const confirm = async () => {
    setResult("wait");
    try {
      await api.confirmPair(session.session, true);
    } catch (e) {
      setResult("fail");
      warn("Không xác nhận được ghép đôi: " + errorText(e));
    }
  };
  // Closing before the end cancels: the other device must not stay half-paired.
  const close = () => {
    if (open) void api.confirmPair(session.session, false).catch(() => {});
    onClose();
  };

  useEffect(() => {
    const un = onCoreEvent((ev) => {
      if (ev.type === "pair_result" && ev.peer === session.peer.device_id) {
        setResult(ev.ok ? "ok" : "fail");
        void refresh();
      }
    });
    return () => void un.then((f) => f());
  }, [session.peer.device_id, refresh]);

  useEffect(() => {
    if (result !== "ok") return;
    const t = window.setTimeout(onClose, 1200);
    return () => window.clearTimeout(t);
  }, [result, onClose]);

  return (
    <Modal label="Ghép đôi" onClose={close}>
      <Pairs them={session.peer.platform} />
      {result === "confirm" && (
        <>
          <div style={{ fontSize: 17, fontWeight: 600 }}>Ghép đôi với {session.peer.name}?</div>
          <div className="muted small">Chỉ xác nhận khi máy kia đang hiện đúng mã này. Máy kia không hiện mã, hoặc mã khác: bấm Hủy.</div>
          <Digits code={session.code} />
          <Countdown left={Math.min(left, PAIR_SECONDS)} />
        </>
      )}
      {result === "wait" && (
        <>
          <div style={{ fontSize: 17, fontWeight: 600 }}>Đang chờ {session.peer.name} đồng ý</div>
          <div className="muted small">Mã trên máy kia phải giống mã này</div>
          <Digits code={session.code} />
          <Countdown left={Math.min(left, PAIR_SECONDS)} />
        </>
      )}
      {result === "ok" && (
        <>
          <div style={{ fontSize: 17, fontWeight: 600, color: "var(--ok)" }}>Đã ghép đôi với {session.peer.name}</div>
          <div className="muted small">Từ giờ clipboard và file sẽ đi thẳng giữa hai máy</div>
        </>
      )}
      {result === "fail" && (
        <>
          <div style={{ fontSize: 17, fontWeight: 600 }}>Chưa ghép đôi được</div>
          <div className="muted small">{session.peer.name} đã từ chối, hoặc hết 60 giây mà chưa đủ hai máy xác nhận</div>
        </>
      )}
      <div className="act">
        <button className="btn" onClick={close}>
          {open ? (
            <>
              <X size={16} />
              Hủy
            </>
          ) : (
            "Đóng"
          )}
        </button>
        {result === "confirm" && (
          <button className="btn primary" onClick={() => void confirm()}>
            <Check size={18} />
            Mã khớp, xác nhận
          </button>
        )}
      </div>
    </Modal>
  );
}
