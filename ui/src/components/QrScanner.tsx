// Android QR scanner (Req 3.8): the camera runs behind the webview, which is
// made transparent while scanning; this draws the frame, the hint and "Hủy".
import { useEffect } from "react";
import { createPortal } from "react-dom";
import { onBackButtonPress } from "@tauri-apps/api/app";
import { Format, cancel, scan } from "@tauri-apps/plugin-barcode-scanner";
import { X } from "lucide-react";

/** `onResult` gets the scanned text; `onClose` the error, or null when the user cancelled. */
export function QrScanner({ onResult, onClose }: { onResult: (text: string) => void; onClose: (err: unknown) => void }) {
  useEffect(() => {
    let live = true;
    document.documentElement.classList.add("scanning");
    scan({ formats: [Format.QRCode], windowed: true }).then(
      (r) => live && onResult(r.content),
      (e) => live && onClose(String(e).includes("cancel") ? null : e),
    );
    const back = onBackButtonPress(() => void cancel().catch(() => {}));
    return () => {
      live = false;
      document.documentElement.classList.remove("scanning");
      void back.then((l) => l.unregister()).catch(() => {});
      void cancel().catch(() => {});
    };
    // Starts once; the parent unmounts this to stop.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return createPortal(
    <div className="scan" role="dialog" aria-label="Quét mã QR">
      <div className="scan-top">
        <b>Quét mã QR</b>
        <span>Trên máy kia mở AutoSync → Thiết bị → Mã QR, rồi đưa mã vào khung</span>
      </div>
      <div className="scan-win">
        <i className="c tl" />
        <i className="c tr" />
        <i className="c bl" />
        <i className="c br" />
        <i className="ray" />
      </div>
      <button className="btn scan-x" onClick={() => void cancel().catch(() => onClose(null))}>
        <X size={18} />
        Hủy
      </button>
    </div>,
    document.body,
  );
}
