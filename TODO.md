# TODO

- [ ] Top-bar meters get clipped on narrow windows: they scroll horizontally with a hidden
      scrollbar, so the last meter is cut off under the bell (`src/ui.rs`).
- [ ] Confirm the phone QR fix with the user: the tray item "Phone view (QR code)..." showed
      no QR code. The opener now uses ShellExecuteW (`open_pair_page` in `src/phone.rs`), and a
      "Phone" button was added to the sidebar toolbar. The user hasn't confirmed it works yet.
