//! What the keyboard hook does with each key, apart from Windows: whether a
//! key goes to Windows, to the computer or to neither, and when
//! Control-Windows-Escape switches the keyboard.
//!
//! - A key whose press was kept from Windows has its release kept too, and
//!   its release goes to the computer only if its press did.
//! - A key whose press went to Windows, such as Control and Windows held
//!   when the shortcut starts capture, has its release go to Windows and not
//!   to the computer; its auto-repeats while capturing go to neither.
//! - A key kept from Windows while Windows has a Windows key down would
//!   leave that key's release opening Start, so that release is kept and
//!   sent again after a key that does nothing.

use std::collections::HashMap;

pub const VK_ESCAPE: u32 = 0x1B;
pub const VK_CONTROL: u32 = 0x11;
pub const VK_LWIN: u32 = 0x5B;
pub const VK_RWIN: u32 = 0x5C;

/// A key event the hook saw, from the keyboard rather than a program.
pub struct Key {
    /// Scan code, extended flag and virtual key, to match presses with releases.
    pub id: u32,
    pub vk: u32,
    pub code: Option<&'static str>,
    pub up: bool,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    /// Windows gets the key.
    Pass,
    /// Kept from Windows and not sent.
    Swallow,
    /// Kept from Windows and sent to the computer.
    Send { code: &'static str, down: bool, repeat: bool },
    /// Control-Windows-Escape, kept from Windows: capture switches on or off.
    Shortcut,
    /// A Windows key's release, kept from Windows, to be sent to Windows
    /// again after a key that does nothing, so Start doesn't open.
    MaskedWinUp,
}

#[derive(Default)]
pub struct Keys {
    /// A session is connected: Control-Windows-Escape starts capture.
    pub armed: bool,
    pub capturing: bool,
    /// Keys whose press was kept from Windows, by id, with their codes.
    taken: HashMap<u32, Option<&'static str>>,
    /// Keys sent down to the computer, by id.
    sent: HashMap<u32, &'static str>,
    /// A key was kept from Windows while Windows had a Windows key down.
    mask_win: bool,
}

fn is_win(vk: u32) -> bool {
    vk == VK_LWIN || vk == VK_RWIN
}

impl Keys {
    /// The action for a key. `os_down` is Windows' key state, which has
    /// the keys that went to Windows and not the current key.
    pub fn key(&mut self, key: &Key, in_front: bool, os_down: impl Fn(u32) -> bool) -> Action {
        if key.up {
            if self.taken.remove(&key.id).is_some() {
                return match self.sent.remove(&key.id) {
                    Some(code) => Action::Send { code, down: false, repeat: false },
                    None => Action::Swallow,
                };
            }
            if self.mask_win && is_win(key.vk) {
                self.mask_win = false;
                return Action::MaskedWinUp;
            }
            return Action::Pass;
        }
        let action = self.press(key, in_front, &os_down);
        if action != Action::Pass && (os_down(VK_LWIN) || os_down(VK_RWIN)) {
            self.mask_win = true;
        }
        action
    }

    fn press(&mut self, key: &Key, in_front: bool, os_down: &impl Fn(u32) -> bool) -> Action {
        // Auto-repeat of a key whose press was kept from Windows.
        if self.taken.contains_key(&key.id) {
            return match self.sent.get(&key.id) {
                Some(&code) => Action::Send { code, down: true, repeat: true },
                None => Action::Swallow,
            };
        }
        // Auto-repeat of a key whose press went to Windows.
        let windows_has_it = os_down(key.vk);
        if in_front
            && (self.capturing || self.armed)
            && !windows_has_it
            && key.vk == VK_ESCAPE
            && self.held(&["ControlLeft", "ControlRight"], &[VK_CONTROL], os_down)
            && self.held(&["MetaLeft", "MetaRight"], &[VK_LWIN, VK_RWIN], os_down)
        {
            self.taken.insert(key.id, key.code);
            return Action::Shortcut;
        }
        if !self.capturing || !in_front {
            return Action::Pass;
        }
        if windows_has_it {
            return Action::Swallow;
        }
        self.taken.insert(key.id, key.code);
        match key.code {
            Some(code) => {
                self.sent.insert(key.id, code);
                Action::Send { code, down: true, repeat: false }
            }
            None => Action::Swallow,
        }
    }

    /// Whether any of the keys is held. Keys kept from Windows aren't in
    /// Windows' key state, so they're found among the keys taken; keys that
    /// went to Windows are in Windows' key state.
    fn held(&self, codes: &[&str], vks: &[u32], os_down: &impl Fn(u32) -> bool) -> bool {
        self.taken.values().flatten().any(|c| codes.contains(c)) || vks.iter().any(|&vk| os_down(vk))
    }

    /// Stops capture, returning the keys to release on the computer.
    /// Their releases are still kept from Windows.
    pub fn stop(&mut self) -> Vec<&'static str> {
        self.capturing = false;
        self.sent.drain().map(|(_, code)| code).collect()
    }

    /// Whether the hook has nothing left to do.
    pub fn idle(&self) -> bool {
        !self.armed && !self.capturing && self.taken.is_empty() && !self.mask_win
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashSet;

    const LCTRL: (u32, u32, &str) = (0x1D, 0xA2, "ControlLeft");
    const LWIN: (u32, u32, &str) = (0x15B, VK_LWIN, "MetaLeft");
    const ESC: (u32, u32, &str) = (0x01, VK_ESCAPE, "Escape");
    const KEY_A: (u32, u32, &str) = (0x1E, 0x41, "KeyA");

    /// The hook and Windows' key state, which has the keys passed to Windows.
    struct Sim {
        keys: Keys,
        windows: RefCell<HashSet<u32>>,
        in_front: bool,
    }

    impl Sim {
        fn new(armed: bool, capturing: bool) -> Sim {
            Sim { keys: Keys { armed, capturing, ..Keys::default() }, windows: RefCell::default(), in_front: true }
        }

        fn event(&mut self, (scan, vk, code): (u32, u32, &'static str), up: bool) -> Action {
            let key = Key { id: scan | (vk << 16), vk, code: Some(code), up };
            let windows = &self.windows;
            let os_down = |v: u32| {
                let w = windows.borrow();
                w.contains(&v) || (v == VK_CONTROL && (w.contains(&0xA2) || w.contains(&0xA3)))
            };
            let action = self.keys.key(&key, self.in_front, os_down);
            // What Windows' key state has afterwards.
            if matches!(action, Action::Pass | Action::MaskedWinUp) {
                if up {
                    self.windows.borrow_mut().remove(&vk);
                } else {
                    self.windows.borrow_mut().insert(vk);
                }
            }
            action
        }

        fn down(&mut self, key: (u32, u32, &'static str)) -> Action {
            self.event(key, false)
        }

        fn up(&mut self, key: (u32, u32, &'static str)) -> Action {
            self.event(key, true)
        }
    }

    fn send(code: &'static str, down: bool, repeat: bool) -> Action {
        Action::Send { code, down, repeat }
    }

    #[test]
    fn shortcut_starts_capture_and_control_and_windows_go_back_to_windows() {
        let mut s = Sim::new(true, false);
        assert_eq!(s.down(LCTRL), Action::Pass);
        assert_eq!(s.down(LWIN), Action::Pass);
        assert_eq!(s.down(ESC), Action::Shortcut);
        s.keys.capturing = true;
        // Escape's auto-repeat doesn't switch capture off again.
        assert_eq!(s.down(ESC), Action::Swallow);
        assert_eq!(s.down(ESC), Action::Swallow);
        // Control's auto-repeat goes to neither.
        assert_eq!(s.down(LCTRL), Action::Swallow);
        assert_eq!(s.up(ESC), Action::Swallow);
        assert_eq!(s.up(LCTRL), Action::Pass);
        // Windows had Windows down while Escape was kept from it.
        assert_eq!(s.up(LWIN), Action::MaskedWinUp);
        assert!(s.windows.borrow().is_empty());
        assert_eq!(s.down(KEY_A), send("KeyA", true, false));
        assert_eq!(s.up(KEY_A), send("KeyA", false, false));
    }

    #[test]
    fn shortcut_stops_capture_and_keys_taken_stay_kept_from_windows() {
        let mut s = Sim::new(true, true);
        assert_eq!(s.down(LCTRL), send("ControlLeft", true, false));
        assert_eq!(s.down(LWIN), send("MetaLeft", true, false));
        // Windows' key state doesn't have Control and Windows.
        assert!(s.windows.borrow().is_empty());
        assert_eq!(s.down(ESC), Action::Shortcut);
        let mut released = s.keys.stop();
        released.sort();
        assert_eq!(released, ["ControlLeft", "MetaLeft"]);
        assert_eq!(s.down(ESC), Action::Swallow);
        assert_eq!(s.up(ESC), Action::Swallow);
        assert_eq!(s.up(LWIN), Action::Swallow);
        assert_eq!(s.up(LCTRL), Action::Swallow);
        assert_eq!(s.down(KEY_A), Action::Pass);
    }

    #[test]
    fn shortcut_switches_back_and_forth_while_control_and_windows_are_held() {
        // Taken while capturing, then held after capture stops.
        let mut s = Sim::new(true, true);
        s.down(LCTRL);
        s.down(LWIN);
        assert_eq!(s.down(ESC), Action::Shortcut);
        s.keys.stop();
        s.up(ESC);
        assert_eq!(s.down(ESC), Action::Shortcut);
        s.keys.capturing = true;
        s.up(ESC);
        assert_eq!(s.up(LWIN), Action::Swallow);
        assert_eq!(s.up(LCTRL), Action::Swallow);

        // Held by Windows when capture starts.
        let mut s = Sim::new(true, false);
        s.down(LCTRL);
        s.down(LWIN);
        assert_eq!(s.down(ESC), Action::Shortcut);
        s.keys.capturing = true;
        s.up(ESC);
        assert_eq!(s.down(ESC), Action::Shortcut);
        assert!(s.keys.stop().is_empty());
        s.up(ESC);
        assert_eq!(s.up(LCTRL), Action::Pass);
        assert_eq!(s.up(LWIN), Action::MaskedWinUp);
    }

    #[test]
    fn shortcut_needs_a_session_and_the_window_in_front() {
        let mut s = Sim::new(false, false);
        s.down(LCTRL);
        s.down(LWIN);
        assert_eq!(s.down(ESC), Action::Pass);
        assert_eq!(s.up(LWIN), Action::Pass);

        let mut s = Sim::new(true, false);
        s.in_front = false;
        s.down(LCTRL);
        s.down(LWIN);
        assert_eq!(s.down(ESC), Action::Pass);
    }

    #[test]
    fn escape_without_both_modifiers_is_a_key() {
        let mut s = Sim::new(true, true);
        s.down(LCTRL);
        assert_eq!(s.down(ESC), send("Escape", true, false));
        let mut s = Sim::new(true, false);
        s.down(LWIN);
        assert_eq!(s.down(ESC), Action::Pass);
        assert_eq!(s.up(LWIN), Action::Pass);
    }

    #[test]
    fn windows_key_held_by_windows_while_keys_are_sent_does_not_open_start() {
        let mut s = Sim::new(true, false);
        s.down(LWIN);
        s.keys.capturing = true;
        assert_eq!(s.down(KEY_A), send("KeyA", true, false));
        assert_eq!(s.up(KEY_A), send("KeyA", false, false));
        assert_eq!(s.up(LWIN), Action::MaskedWinUp);
        // Once only.
        s.keys.stop();
        assert_eq!(s.down(LWIN), Action::Pass);
        assert_eq!(s.up(LWIN), Action::Pass);
        // Auto-repeat kept from Windows.
        s.down(LWIN);
        s.keys.capturing = true;
        assert_eq!(s.down(LWIN), Action::Swallow);
        s.keys.stop();
        assert_eq!(s.up(LWIN), Action::MaskedWinUp);
    }

    #[test]
    fn hook_is_idle_once_disarmed_and_kept_releases_have_arrived() {
        let mut s = Sim::new(true, true);
        s.down(KEY_A);
        s.keys.stop();
        s.keys.armed = false;
        assert!(!s.keys.idle());
        assert_eq!(s.up(KEY_A), Action::Swallow);
        assert!(s.keys.idle());
    }

    #[test]
    fn keys_without_codes_are_kept_from_windows() {
        let mut s = Sim::new(true, true);
        let key = Key { id: 0x99, vk: 0xFF, code: None, up: false };
        assert_eq!(s.keys.key(&key, true, |_| false), Action::Swallow);
        let key = Key { up: true, ..key };
        assert_eq!(s.keys.key(&key, true, |_| false), Action::Swallow);
    }
}
