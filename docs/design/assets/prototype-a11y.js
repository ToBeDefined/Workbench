/* Shared offline accessibility kit for Workstation v2 HTML design prototypes.
 * Provides:
 *   1. DialogManager: role="dialog", aria-modal="true", aria-labelledby/label,
 *      Tab/Shift+Tab focus trap, Escape dismissal, and trigger focus restoration.
 *   2. Keyboard activation helpers (Enter/Space) for custom HTML/SVG controls.
 *   3. ARIA state synchronizers for segmented/toggle buttons and tab groups.
 */
(function (global) {
  "use strict";

  var FOCUSABLE_SELECTOR = [
    'a[href]',
    'area[href]',
    'button:not([disabled])',
    'input:not([disabled]):not([type="hidden"])',
    'select:not([disabled])',
    'textarea:not([disabled])',
    'iframe',
    'summary',
    '[tabindex]:not([tabindex="-1"])',
    '[contenteditable="true"]'
  ].join(',');

  var idCounter = 0;

  function ensureId(el, prefix) {
    if (!el) return "";
    if (!el.id) {
      idCounter += 1;
      el.id = (prefix || "a11y-id") + "-" + idCounter;
    }
    return el.id;
  }

  function isVisible(el) {
    if (!el || !el.isConnected) return false;
    var style = global.getComputedStyle(el);
    if (style.display === "none" || style.visibility === "hidden") return false;
    if (el.offsetWidth === 0 && el.offsetHeight === 0 && el.getClientRects().length === 0) {
      return false;
    }
    return true;
  }

  function getFocusableElements(container) {
    if (!container) return [];
    var nodes = Array.prototype.slice.call(container.querySelectorAll(FOCUSABLE_SELECTOR));
    return nodes.filter(isVisible);
  }

  function createDialogManager() {
    var active = null; // { key, el, previousFocus, onClose, keyHandler }

    function deactivate(key) {
      if (!active) return;
      if (key && active.key !== key) return;
      var prev = active;
      active = null;
      document.removeEventListener("keydown", prev.keyHandler, true);
      if (prev.previousFocus && prev.previousFocus.isConnected && typeof prev.previousFocus.focus === "function") {
        try {
          prev.previousFocus.focus();
        } catch (_) {
          // Ignore focus errors on detached/unfocusable nodes
        }
      }
    }

    function activate(dialogEl, opts) {
      opts = opts || {};
      if (!dialogEl) return;

      var key = opts.key || dialogEl.id || "dialog";
      var preservedTrigger = null;

      if (active && active.key === key) {
        // Same dialog re-rendered (e.g. toggling a segmented option inside the modal):
        // keep the original trigger so focus restoration still returns to it on close.
        preservedTrigger = active.previousFocus;
        document.removeEventListener("keydown", active.keyHandler, true);
      } else if (active) {
        preservedTrigger = active.previousFocus;
        document.removeEventListener("keydown", active.keyHandler, true);
      } else {
        preservedTrigger = document.activeElement instanceof Element ? document.activeElement : null;
      }

      dialogEl.setAttribute("role", "dialog");
      dialogEl.setAttribute("aria-modal", "true");
      if (!dialogEl.hasAttribute("tabindex")) {
        dialogEl.setAttribute("tabindex", "-1");
      }

      if (opts.labelEl) {
        var labelId = ensureId(opts.labelEl, "a11y-dialog-title");
        dialogEl.setAttribute("aria-labelledby", labelId);
        dialogEl.removeAttribute("aria-label");
      } else if (opts.label) {
        dialogEl.setAttribute("aria-label", opts.label);
      }

      var onClose = typeof opts.onClose === "function" ? opts.onClose : null;

      var keyHandler = function (e) {
        if (!active || active.el !== dialogEl) return;

        if (e.key === "Escape") {
          if (onClose) {
            e.preventDefault();
            e.stopPropagation();
            onClose();
          }
          return;
        }

        if (e.key === "Tab") {
          var focusables = getFocusableElements(dialogEl);
          if (focusables.length === 0) {
            e.preventDefault();
            dialogEl.focus();
            return;
          }
          var first = focusables[0];
          var last = focusables[focusables.length - 1];
          var current = document.activeElement;

          if (!dialogEl.contains(current)) {
            e.preventDefault();
            (e.shiftKey ? last : first).focus();
            return;
          }

          if (e.shiftKey) {
            if (current === first || current === dialogEl) {
              e.preventDefault();
              last.focus();
            }
          } else {
            if (current === last) {
              e.preventDefault();
              first.focus();
            }
          }
        }
      };

      active = {
        key: key,
        el: dialogEl,
        previousFocus: preservedTrigger,
        onClose: onClose,
        keyHandler: keyHandler
      };

      document.addEventListener("keydown", keyHandler, true);

      // Only move focus inside if focus is not already inside this dialog
      if (!dialogEl.contains(document.activeElement)) {
        var target = null;
        if (opts.initialFocus && dialogEl.contains(opts.initialFocus) && isVisible(opts.initialFocus)) {
          target = opts.initialFocus;
        } else {
          var focusables = getFocusableElements(dialogEl);
          target = focusables.length > 0 ? focusables[0] : dialogEl;
        }
        if (target && typeof target.focus === "function") {
          target.focus();
        }
      }
    }

    return {
      activate: activate,
      deactivate: deactivate,
      getActiveKey: function () {
        return active ? active.key : null;
      }
    };
  }

  function makeActivatable(el, opts) {
    if (!el) return;
    opts = opts || {};
    var role = opts.role || "button";
    if (!el.hasAttribute("tabindex")) {
      el.setAttribute("tabindex", "0");
    }
    if (!el.hasAttribute("role")) {
      el.setAttribute("role", role);
    }
    if (opts.label && !el.hasAttribute("aria-label")) {
      el.setAttribute("aria-label", opts.label);
    }
    if (typeof opts.pressed === "boolean") {
      el.setAttribute("aria-pressed", String(opts.pressed));
    }
    if (typeof opts.selected === "boolean") {
      el.setAttribute("aria-selected", String(opts.selected));
    }
  }

  function bindKeyboardActivation(root, selector, onActivate) {
    var target = root || document;
    var handler = function (e) {
      if (e.key !== "Enter" && e.key !== " " && e.key !== "Spacebar") return;
      var matched = e.target && typeof e.target.closest === "function" ? e.target.closest(selector) : null;
      if (!matched || !target.contains(matched)) return;
      // Ignore native interactive descendants (e.g. a <button> or <input> inside a card)
      var tag = e.target.tagName ? e.target.tagName.toLowerCase() : "";
      if (e.target !== matched && (tag === "button" || tag === "a" || tag === "input" || tag === "textarea" || tag === "select")) {
        return;
      }
      e.preventDefault();
      if (typeof onActivate === "function") {
        onActivate(matched, e);
      } else if (typeof matched.click === "function") {
        matched.click();
      } else {
        // SVG elements in older WebKit may not expose .click()
        matched.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
      }
    };
    target.addEventListener("keydown", handler);
    return function unbind() {
      target.removeEventListener("keydown", handler);
    };
  }

  function syncPressedGroup(container, itemSelector, isActiveFn) {
    if (!container) return;
    var items = container.querySelectorAll(itemSelector);
    items.forEach(function (item) {
      var active = typeof isActiveFn === "function"
        ? Boolean(isActiveFn(item))
        : (item.classList.contains("active") || item.classList.contains("on"));
      item.setAttribute("aria-pressed", active ? "true" : "false");
    });
  }

  function syncTabGroup(container, tabSelector, isSelectedFn) {
    if (!container) return;
    if (!container.hasAttribute("role")) {
      container.setAttribute("role", "tablist");
    }
    var tabs = container.querySelectorAll(tabSelector);
    tabs.forEach(function (tab) {
      tab.setAttribute("role", "tab");
      var selected = typeof isSelectedFn === "function"
        ? Boolean(isSelectedFn(tab))
        : (tab.classList.contains("active") || tab.classList.contains("on"));
      tab.setAttribute("aria-selected", selected ? "true" : "false");
    });
  }

  global.PrototypeA11y = {
    DialogManager: createDialogManager(),
    createDialogManager: createDialogManager,
    makeActivatable: makeActivatable,
    bindKeyboardActivation: bindKeyboardActivation,
    syncPressedGroup: syncPressedGroup,
    syncTabGroup: syncTabGroup,
    getFocusableElements: getFocusableElements,
    ensureId: ensureId
  };
})(window);
