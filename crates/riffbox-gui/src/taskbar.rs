use eframe::egui;
use std::sync::mpsc::Sender;
use std::sync::OnceLock;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{RegisterHotKey, HOT_KEY_MODIFIERS};
use windows::Win32::UI::Shell::{
    ITaskbarList3, TaskbarList, THBF_ENABLED, THBN_CLICKED, THB_FLAGS, THB_ICON, THB_TOOLTIP,
    THUMBBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateIcon, DestroyIcon, FindWindowW, SetWindowLongPtrW, GWLP_WNDPROC, HICON,
    WM_COMMAND, WM_HOTKEY, WNDPROC,
};

pub const BTN_PREV: u32 = 1001;
pub const BTN_PLAY_PAUSE: u32 = 1002;
pub const BTN_NEXT: u32 = 1003;

#[derive(Debug, Clone, Copy)]
pub enum TaskbarAction {
    Prev,
    PlayPause,
    Next,
}

static ORIG_WNDPROC: OnceLock<isize> = OnceLock::new();
static ACTION_TX: OnceLock<(Sender<TaskbarAction>, egui::Context)> = OnceLock::new();
static INITIALIZED: OnceLock<bool> = OnceLock::new();

fn make_1bit_icon(xor_rows: [u16; 16]) -> HICON {
    let mut and_mask = [0u8; 32];
    let mut xor_mask = [0u8; 32];
    for (row_idx, bits) in xor_rows.iter().enumerate() {
        let and_bits = !*bits;
        and_mask[row_idx * 2] = (and_bits >> 8) as u8;
        and_mask[row_idx * 2 + 1] = (and_bits & 0xFF) as u8;
        xor_mask[row_idx * 2] = (*bits >> 8) as u8;
        xor_mask[row_idx * 2 + 1] = (*bits & 0xFF) as u8;
    }
    unsafe {
        CreateIcon(None, 16, 16, 1, 1, and_mask.as_ptr(), xor_mask.as_ptr()).unwrap_or_default()
    }
}

fn copy_tooltip(dst: &mut [u16; 260], text: &str) {
    for (slot, ch) in dst.iter_mut().zip(text.encode_utf16()) {
        *slot = ch;
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_HOTKEY {
        let id = wparam.0 as u32;
        if let Some((tx, ctx)) = ACTION_TX.get() {
            let action = match id {
                BTN_PREV => Some(TaskbarAction::Prev),
                BTN_PLAY_PAUSE => Some(TaskbarAction::PlayPause),
                BTN_NEXT => Some(TaskbarAction::Next),
                _ => None,
            };
            if let Some(act) = action {
                let _ = tx.send(act);
                ctx.request_repaint();
                return LRESULT(0);
            }
        }
    }

    if msg == WM_COMMAND {
        let hi = ((wparam.0 >> 16) & 0xFFFF) as u32;
        let lo = (wparam.0 & 0xFFFF) as u32;
        if hi == THBN_CLICKED {
            if let Some((tx, ctx)) = ACTION_TX.get() {
                let action = match lo {
                    BTN_PREV => Some(TaskbarAction::Prev),
                    BTN_PLAY_PAUSE => Some(TaskbarAction::PlayPause),
                    BTN_NEXT => Some(TaskbarAction::Next),
                    _ => None,
                };
                if let Some(act) = action {
                    let _ = tx.send(act);
                    ctx.request_repaint();
                    return LRESULT(0);
                }
            }
        }
    }

    if let Some(&orig) = ORIG_WNDPROC.get() {
        let proc_fn: WNDPROC = std::mem::transmute(orig);
        CallWindowProcW(proc_fn, hwnd, msg, wparam, lparam)
    } else {
        LRESULT(0)
    }
}

pub fn init_once(tx: Sender<TaskbarAction>, ctx: egui::Context) {
    if INITIALIZED.get().is_some() {
        return;
    }
    unsafe {
        let Ok(hwnd) = FindWindowW(None, w!("RiffBox")) else {
            return;
        };
        if hwnd.0.is_null() {
            return;
        }
        let _ = INITIALIZED.set(true);
        let _ = ACTION_TX.set((tx, ctx));

        let orig = SetWindowLongPtrW(hwnd, GWLP_WNDPROC, wnd_proc as isize);
        let _ = ORIG_WNDPROC.set(orig);

        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(taskbar): Result<ITaskbarList3, _> =
            CoCreateInstance(&TaskbarList, None, CLSCTX_INPROC_SERVER)
        else {
            return;
        };
        if taskbar.HrInit().is_err() {
            return;
        }

        // 16x16 Prev (|<)
        let prev_icon = make_1bit_icon([
            0x0000, 0x0000, 0x0C18, 0x0C38, 0x0C78, 0x0CF8, 0x0DF8, 0x0FF8, 0x0DF8, 0x0CF8, 0x0C78,
            0x0C38, 0x0C18, 0x0000, 0x0000, 0x0000,
        ]);
        // 16x16 Play/Pause (>||)
        let play_icon = make_1bit_icon([
            0x0000, 0x0000, 0x2066, 0x3066, 0x3866, 0x3C66, 0x3E66, 0x3F66, 0x3E66, 0x3C66, 0x3866,
            0x3066, 0x2066, 0x0000, 0x0000, 0x0000,
        ]);
        // 16x16 Next (>|)
        let next_icon = make_1bit_icon([
            0x0000, 0x0000, 0x1830, 0x1C30, 0x1E30, 0x1F30, 0x1FB0, 0x1FF0, 0x1FB0, 0x1F30, 0x1E30,
            0x1C30, 0x1830, 0x0000, 0x0000, 0x0000,
        ]);

        let mask = THB_ICON | THB_TOOLTIP | THB_FLAGS;
        let mut buttons = [
            THUMBBUTTON {
                dwMask: mask,
                iId: BTN_PREV,
                iBitmap: 0,
                hIcon: prev_icon,
                szTip: [0; 260],
                dwFlags: THBF_ENABLED,
            },
            THUMBBUTTON {
                dwMask: mask,
                iId: BTN_PLAY_PAUSE,
                iBitmap: 0,
                hIcon: play_icon,
                szTip: [0; 260],
                dwFlags: THBF_ENABLED,
            },
            THUMBBUTTON {
                dwMask: mask,
                iId: BTN_NEXT,
                iBitmap: 0,
                hIcon: next_icon,
                szTip: [0; 260],
                dwFlags: THBF_ENABLED,
            },
        ];
        copy_tooltip(&mut buttons[0].szTip, "Previous Track");
        copy_tooltip(&mut buttons[1].szTip, "Play / Pause");
        copy_tooltip(&mut buttons[2].szTip, "Next Track");

        let _ = taskbar.ThumbBarAddButtons(hwnd, &buttons);

        // Register global multimedia hardware keys (Prev / Play-Pause / Next)
        let _ = RegisterHotKey(hwnd, BTN_PREV as i32, HOT_KEY_MODIFIERS(0), 0xB1);
        let _ = RegisterHotKey(hwnd, BTN_PLAY_PAUSE as i32, HOT_KEY_MODIFIERS(0), 0xB3);
        let _ = RegisterHotKey(hwnd, BTN_NEXT as i32, HOT_KEY_MODIFIERS(0), 0xB0);

        let _ = DestroyIcon(prev_icon);
        let _ = DestroyIcon(play_icon);
        let _ = DestroyIcon(next_icon);
    }
}
