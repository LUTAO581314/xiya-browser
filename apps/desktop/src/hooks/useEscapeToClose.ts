import { useEffect, useRef } from 'react';

// Most recently opened modal owns Escape. This prevents an underlying inline
// panel (for example ProxyForm) from consuming Escape while a dialog is on top.
const escapeStack: symbol[] = [];

/** Close a modal/panel on Escape without stealing IME composition or in-flight writes. */
export function useEscapeToClose(open: boolean, disabled: boolean, onClose: () => void) {
  const tokenRef = useRef<symbol | null>(null);
  if (!tokenRef.current) tokenRef.current = Symbol('escape-modal');
  const stateRef = useRef({ disabled, onClose });
  stateRef.current = { disabled, onClose };

  useEffect(() => {
    if (!open) return;
    const token = tokenRef.current!;
    escapeStack.push(token);
    const onKeyDown = (event: KeyboardEvent) => {
      if (escapeStack[escapeStack.length - 1] !== token) return;
      if (event.key !== 'Escape' || event.isComposing || event.keyCode === 229) return;
      if (stateRef.current.disabled) {
        // Consume Escape while an in-flight write blocks closing so it cannot
        // leak through to an underlying panel or the global shortcut handler.
        event.preventDefault();
        event.stopImmediatePropagation();
        return;
      }
      if (event.defaultPrevented) return;
      event.preventDefault();
      event.stopImmediatePropagation();
      stateRef.current.onClose();
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => {
      window.removeEventListener('keydown', onKeyDown, true);
      const index = escapeStack.lastIndexOf(token);
      if (index >= 0) escapeStack.splice(index, 1);
    };
  }, [open]);
}
