// Bottom navigation for Android and narrow windows (shown by CSS below 760px).
import { activeTransfers } from "../lib/state";
import { NAV } from "./Sidebar";
import { useApp, type Screen } from "./ui";

export function MobileNav({ screen }: { screen: Screen }) {
  const { state, go } = useApp();
  const active = activeTransfers(state).length;
  return (
    <nav className="bnav" aria-label="Màn hình">
      {NAV.map(({ id, label, Icon }) => (
        <button key={id} className={screen === id ? "on" : ""} aria-current={screen === id ? "page" : undefined} onClick={() => go(id)}>
          <span className="pill">
            <Icon size={20} strokeWidth={1.8} />
            {id === "transfers" && active > 0 && (
              <b className="badge num" aria-label={active + " đang chạy"}>
                {active}
              </b>
            )}
          </span>
          {label}
        </button>
      ))}
    </nav>
  );
}
