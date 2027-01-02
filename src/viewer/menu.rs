//! The commands on the current picture: context menu and keyboard shortcuts.

use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Command {
    Open = 2000,
    OpenFolder,
    Copy,
    Edit,
    Crop,
    SaveAs,
    Rename,
    Wallpaper,
    Topmost,
    Info,
    Delete,
}

impl Command {
    const ALL: [Command; 11] = [
        Command::Open,
        Command::OpenFolder,
        Command::Copy,
        Command::Edit,
        Command::Crop,
        Command::SaveAs,
        Command::Rename,
        Command::Wallpaper,
        Command::Topmost,
        Command::Info,
        Command::Delete,
    ];

    /// Menu text, with the shortcut after the tab.
    fn label(self) -> &'static str {
        match self {
            Command::Open => "打开文件\tCtrl+O",
            Command::OpenFolder => "打开文件夹\tCtrl+Shift+O",
            Command::Copy => "复制\tCtrl+C",
            Command::Edit => "编辑\tCtrl+P",
            Command::Crop => "剪裁与旋转\tCtrl+E",
            Command::SaveAs => "另存为\tCtrl+S",
            Command::Rename => "重命名\tF2",
            Command::Wallpaper => "设为壁纸\tF3",
            Command::Topmost => "窗口置顶\tT",
            Command::Info => "图像信息\tI",
            Command::Delete => "删除\tDelete",
        }
    }
}

/// The command bound to a virtual key, if any.
pub(super) fn key_command(vk: u16, ctrl: bool, shift: bool) -> Option<Command> {
    Some(match (vk, ctrl) {
        (0x4F, true) if shift => Command::OpenFolder, // Ctrl+Shift+O
        (0x4F, true) => Command::Open,                // Ctrl+O
        (0x43, true) => Command::Copy,                // Ctrl+C
        (0x45, true) => Command::Crop,                // Ctrl+E
        (0x50, true) => Command::Edit,                // Ctrl+P
        (0x53, true) => Command::SaveAs,              // Ctrl+S
        (0x71, _) => Command::Rename,                 // F2
        (0x72, _) => Command::Wallpaper,              // F3
        (0x54, false) => Command::Topmost,
        (0x49, false) => Command::Info,
        (0x2E, _) => Command::Delete,
        _ => return None,
    })
}

impl Command {
    /// Whether it acts on the picture on screen.
    pub(super) fn needs_picture(self) -> bool {
        !matches!(self, Command::Open | Command::OpenFolder | Command::Topmost)
    }
}

pub(super) fn run_command(hwnd: HWND, command: Command) {
    match command {
        Command::Open => open_image_dialog(hwnd),
        Command::OpenFolder => open_folder_dialog(hwnd),
        Command::Copy => copy_image_to_clipboard(hwnd),
        Command::Edit => open_in_editor(hwnd),
        Command::Crop => start_crop(hwnd),
        Command::SaveAs => save_current_as(hwnd),
        Command::Rename => rename_current_image(hwnd),
        Command::Wallpaper => set_as_wallpaper(hwnd),
        Command::Topmost => toggle_topmost(hwnd),
        Command::Info => toggle_info(hwnd),
        Command::Delete => delete_current_image(hwnd),
    }
}

unsafe fn append(menu: HMENU, command: Command, checked: bool) {
    let text = to_wide(command.label());
    let flags = if checked {
        MF_STRING | MF_CHECKED
    } else {
        MF_STRING
    };
    AppendMenuW(menu, flags, command as usize, text.as_ptr());
}

pub(super) unsafe fn show_context_menu(hwnd: HWND) {
    let menu = CreatePopupMenu();
    if menu.is_null() {
        return;
    }
    let (topmost, info, has_picture, opened_on) = VIEWER.with(|v| {
        let st = v.borrow();
        (
            st.topmost,
            st.show_info,
            st.has_image(),
            st.current_path.clone(),
        )
    });
    let separator = || AppendMenuW(menu, MF_SEPARATOR, 0, std::ptr::null());

    append(menu, Command::Open, false);
    append(menu, Command::OpenFolder, false);
    separator();
    if has_picture {
        for command in [
            Command::Copy,
            Command::Edit,
            Command::Crop,
            Command::SaveAs,
            Command::Rename,
            Command::Wallpaper,
        ] {
            append(menu, command, false);
        }
        separator();
    }
    append(menu, Command::Topmost, topmost);
    if has_picture {
        append(menu, Command::Info, info);
        separator();
        append(menu, Command::Delete, false);
    }

    let mut pt = POINT { x: 0, y: 0 };
    GetCursorPos(&mut pt);
    SetForegroundWindow(hwnd);
    let chosen = TrackPopupMenu(
        menu,
        TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD,
        pt.x,
        pt.y,
        0,
        hwnd,
        std::ptr::null(),
    );
    DestroyMenu(menu);

    // A background load may have replaced the picture while the menu was open.
    if VIEWER.with(|v| v.borrow().current_path != opened_on) {
        return;
    }
    if let Some(command) = Command::ALL.into_iter().find(|&c| c as i32 == chosen) {
        run_command(hwnd, command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_map_to_commands() {
        let key = |vk, ctrl, shift| key_command(vk, ctrl, shift);
        assert_eq!(key(0x4F, true, false), Some(Command::Open));
        assert_eq!(key(0x4F, true, true), Some(Command::OpenFolder));
        assert_eq!(key(0x45, true, false), Some(Command::Crop));
        assert_eq!(key(0x50, true, false), Some(Command::Edit));
        assert_eq!(key(0x53, false, false), None);
        assert_eq!(key(0x54, false, false), Some(Command::Topmost));
        assert_eq!(key(0x54, true, false), None);
    }

    #[test]
    fn every_shortcut_is_shown_in_the_menu() {
        for command in Command::ALL {
            let shown = command.label().contains('\t');
            let bound = (0..=0xFF).any(|vk| {
                [(false, false), (true, false), (true, true)]
                    .iter()
                    .any(|&(ctrl, shift)| key_command(vk, ctrl, shift) == Some(command))
            });
            assert_eq!(shown, bound, "{command:?}");
        }
    }
}
