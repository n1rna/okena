import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";

export interface MenuItem {
  label: string;
  onSelect: () => void;
  danger?: boolean;
  disabled?: boolean;
  /** A rule above this item. */
  separated?: boolean;
}

/**
 * A popup menu anchored to a point (a right-click) or under an element (a
 * "more" button). Closes on a pick, a click elsewhere, Escape, or a scroll.
 */
export function Menu({
  anchor,
  items,
  onClose,
}: {
  anchor: { x: number; y: number };
  items: MenuItem[];
  onClose: () => void;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [position, setPosition] = useState(anchor);

  // Keep the whole menu on screen: a click near an edge would cut it off.
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const { width, height } = el.getBoundingClientRect();
    setPosition({
      x: Math.max(4, Math.min(anchor.x, window.innerWidth - width - 4)),
      y: Math.max(4, Math.min(anchor.y, window.innerHeight - height - 4)),
    });
  }, [anchor]);

  useEffect(() => {
    const onDown = (event: PointerEvent) => {
      if (!ref.current?.contains(event.target as Node)) onClose();
    };
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onClose();
    };
    window.addEventListener("pointerdown", onDown, true);
    window.addEventListener("keydown", onKey);
    window.addEventListener("resize", onClose);
    return () => {
      window.removeEventListener("pointerdown", onDown, true);
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("resize", onClose);
    };
  }, [onClose]);

  return createPortal(
    <div
      ref={ref}
      role="menu"
      className="fixed z-[70] min-w-40 rounded-[var(--ok-radius)] border border-[var(--ok-border)] bg-[var(--ok-panel-raised)] py-1 text-[12px] shadow-2xl"
      style={{ left: position.x, top: position.y }}
      onMouseDown={(event) => event.stopPropagation()}
    >
      {items.map((item) => (
        <div key={item.label}>
          {item.separated && <div className="my-1 border-t border-[var(--ok-border)]" />}
          <button
            role="menuitem"
            disabled={item.disabled}
            className={`block w-full px-3 py-1.5 text-left hover:bg-[var(--ok-hover)] disabled:opacity-40 pointer-coarse:py-2.5 ${
              item.danger ? "text-[var(--ok-red)]" : "text-[var(--ok-text)]"
            }`}
            onClick={() => {
              onClose();
              item.onSelect();
            }}
          >
            {item.label}
          </button>
        </div>
      ))}
    </div>,
    document.body,
  );
}
