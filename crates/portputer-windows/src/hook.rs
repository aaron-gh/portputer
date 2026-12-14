//! Sending the keyboard to the computer: a low-level keyboard hook sees every
//! key before Windows acts on it, so Windows' own shortcuts, such as Alt-Tab
//! and the Windows key, go to the computer too. Only Control-Alt-Delete and
//! Windows-L can't be taken.
//!
//! - The hook is installed while a session is connected, and takes keys only
//!   while capturing or for Control-Windows-Escape. What it does with each
//!   key is in keystate.rs.
//! - Keys are taken only while Portputer's window is in front.
//! - Control-Windows-Escape switches the keyboard between Windows and the
//!   computer, as Control-Command-Escape does on the Mac.
//! - Keys other programs inject go to Windows.
//! - If Portputer stops responding, Windows removes the hook by itself.

use std::cell::RefCell;

use portputer_core::keys;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, SendInput, VIRTUAL_KEY,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::keystate::{Action, Key, Keys};
use crate::ui;

/// An unassigned virtual key, sent while a Windows key is down so its
/// release doesn't open Start.
const VK_MASK: u16 = 0xE8;

pub struct Handlers {
    pub key: fn(&str, bool, bool),
    /// Control-Windows-Escape, run on the window thread.
    pub shortcut: fn(),
}

struct Hook {
    handle: HHOOK,
    handlers: Handlers,
    keys: Keys,
}

thread_local! {
    static HOOK: RefCell<Option<Hook>> = const { RefCell::new(None) };
}

fn install(handlers: Handlers, change: impl FnOnce(&mut Keys)) -> bool {
    HOOK.with(|cell| {
        let mut hook = cell.borrow_mut();
        if hook.is_none() {
            let Ok(handle) = (unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), Some(ui::hinstance()), 0) }) else {
                return false;
            };
            *hook = Some(Hook { handle, handlers, keys: Keys::default() });
        }
        if let Some(h) = hook.as_mut() {
            change(&mut h.keys);
        }
        true
    })
}

fn update(change: impl FnOnce(&mut Hook)) {
    HOOK.with(|cell| {
        let mut hook = cell.borrow_mut();
        if let Some(h) = hook.as_mut() {
            change(h);
        }
        remove_if_idle(&mut hook);
    });
}

/// A session is connected: Control-Windows-Escape starts sending the
/// keyboard. False if Windows wouldn't install the hook.
pub fn arm(handlers: Handlers) -> bool {
    install(handlers, |k| k.armed = true)
}

/// The session ended. The hook stays until every taken key is released.
pub fn disarm() {
    update(|h| h.keys.armed = false);
}

/// Starts taking the keyboard. False if Windows wouldn't install the hook.
pub fn start(handlers: Handlers) -> bool {
    install(handlers, |k| k.capturing = true)
}

/// Gives the keyboard back, releasing on the computer whatever is held
/// there.
pub fn stop() {
    update(|h| {
        for code in h.keys.stop() {
            (h.handlers.key)(code, false, false);
        }
    });
}

fn remove_if_idle(hook: &mut Option<Hook>) {
    if hook.as_ref().is_some_and(|h| h.keys.idle()) {
        if let Some(h) = hook.take() {
            unsafe {
                let _ = UnhookWindowsHookEx(h.handle);
            }
        }
    }
}

fn code_for(info: &KBDLLHOOKSTRUCT) -> Option<&'static str> {
    if let Some(code) = keys::from_windows_vk(info.vkCode as u16) {
        return Some(code);
    }
    let extended = info.flags.0 & LLKHF_EXTENDED.0 != 0;
    let scan = info.scanCode as u16;
    if extended {
        keys::from_windows_scan(0xE000 | scan).or_else(|| keys::from_windows_scan(scan))
    } else {
        keys::from_windows_scan(scan)
    }
}

fn is_down(vk: u32) -> bool {
    unsafe { GetAsyncKeyState(vk as i32) as u16 & 0x8000 != 0 }
}

/// Sends Windows a key that does nothing, then a Windows key's release.
fn send_masked_win_up(vk: u16, scan: u16, extended: bool) {
    let input = |vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    };
    let up = if extended { KEYEVENTF_KEYUP | KEYEVENTF_EXTENDEDKEY } else { KEYEVENTF_KEYUP };
    let inputs = [input(VK_MASK, 0, KEYBD_EVENT_FLAGS(0)), input(VK_MASK, 0, KEYEVENTF_KEYUP), input(vk, scan, up)];
    unsafe {
        SendInput(&inputs, size_of::<INPUT>() as i32);
    }
}

unsafe extern "system" fn hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let pass = || unsafe { CallNextHookEx(None, code, wparam, lparam) };
    if code < 0 {
        return pass();
    }
    let info = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    if info.flags.0 & LLKHF_INJECTED.0 != 0 {
        return pass();
    }
    let extended = info.flags.0 & LLKHF_EXTENDED.0 != 0;
    let key = Key {
        id: info.scanCode | if extended { 0x100 } else { 0 } | (info.vkCode << 16),
        vk: info.vkCode,
        code: code_for(info),
        up: info.flags.0 & LLKHF_UP.0 != 0,
    };
    let action = HOOK.with(|cell| {
        let Ok(mut hook) = cell.try_borrow_mut() else { return Action::Pass };
        let Some(h) = hook.as_mut() else { return Action::Pass };
        let in_front = unsafe { GetForegroundWindow() } == ui::main_window();
        let action = h.keys.key(&key, in_front, is_down);
        match action {
            Action::Send { code, down, repeat } => (h.handlers.key)(code, down, repeat),
            Action::Shortcut => ui::run_on_ui(h.handlers.shortcut),
            Action::MaskedWinUp => {
                let (vk, scan) = (info.vkCode as u16, info.scanCode as u16);
                ui::run_on_ui(move || send_masked_win_up(vk, scan, extended));
            }
            Action::Pass | Action::Swallow => {}
        }
        remove_if_idle(&mut hook);
        action
    });
    if action == Action::Pass { pass() } else { LRESULT(1) }
}
