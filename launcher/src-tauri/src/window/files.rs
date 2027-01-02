//! Files dropped on the window, on Windows. The drop target of `wry` leaves the answer to a drop as the other program
//! offered it, which can read as "moved": that program may then delete its own file. This one takes copies only.

use std::cell::Cell;
use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use tauri::{DragDropEvent, PhysicalPosition, Runtime, WebviewWindow};
use windows::Win32::Foundation::{DRAGDROP_E_INVALIDHWND, HWND, LPARAM, POINTL};
use windows::Win32::System::Com::{
    CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, IDropTarget, IDropTarget_Impl,
    RegisterDragDrop, ReleaseStgMedium, RevokeDragDrop,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{
    DragQueryFileW, HDROP, IShellItemArray, SHCreateShellItemArrayFromDataObject, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::EnumChildWindows;
use windows::core::{BOOL, Ref, Result, implement};

/// Takes the place of the drop targets of `wry`. A window they cannot be taken from keeps its own, whose events still
/// arrive.
pub fn receive<R: Runtime>(window: &WebviewWindow<R>, tell: impl Fn(DragDropEvent) + 'static) {
    let Ok(parent) = window.hwnd() else { return };
    let target: IDropTarget = Target::new(tell).into();
    // SAFETY: the callback runs only during the call, for which `target` lives.
    unsafe {
        let target = LPARAM(&raw const target as isize);
        let _ = EnumChildWindows(Some(parent), Some(replace), target);
    }
}

unsafe extern "system" fn replace(window: HWND, target: LPARAM) -> BOOL {
    // SAFETY: `receive` passes a pointer to its target.
    unsafe {
        let target = &*(target.0 as *const IDropTarget);
        // A window of the web view's own process may say that nothing is registered, as `wry` found.
        if RevokeDragDrop(window) != Err(DRAGDROP_E_INVALIDHWND.into()) {
            let _ = RegisterDragDrop(window, target);
        }
    }
    true.into()
}

#[implement(IDropTarget)]
struct Target {
    tell: Box<dyn Fn(DragDropEvent)>,
    /// Files that can be copied are over the window.
    holds: Cell<bool>,
}

impl Target {
    fn new(tell: impl Fn(DragDropEvent) + 'static) -> Self {
        Self {
            tell: Box::new(tell),
            holds: Cell::new(false),
        }
    }

    fn effect(&self) -> DROPEFFECT {
        if self.holds.get() {
            DROPEFFECT_COPY
        } else {
            DROPEFFECT_NONE
        }
    }

    fn leave(&self) {
        if self.holds.take() {
            (self.tell)(DragDropEvent::Leave);
        }
    }
}

// Windows passes valid pointers to all of these.
impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        // The last drag never ended when its program did in the middle of it.
        self.leave();
        let offered = unsafe { *effect };
        let paths = data.as_ref().map(paths).unwrap_or_default();
        self.holds
            .set(offered.contains(DROPEFFECT_COPY) && !paths.is_empty());
        unsafe { *effect = self.effect() };
        if self.holds.get() {
            let position = PhysicalPosition::default();
            (self.tell)(DragDropEvent::Enter { paths, position });
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, _: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        unsafe { *effect = self.effect() };
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        self.leave();
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        _: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe { *effect = self.effect() };
        if self.holds.take() {
            let paths = data.as_ref().map(paths).unwrap_or_default();
            let position = PhysicalPosition::default();
            (self.tell)(DragDropEvent::Drop { paths, position });
        }
        Ok(())
    }
}

/// The files of a drag. Explorer has no plain list when a path has 260 letters or more, only its own items.
fn paths(data: &IDataObject) -> Vec<PathBuf> {
    listed(data).unwrap_or_else(|_| items(data).unwrap_or_default())
}

fn listed(data: &IDataObject) -> Result<Vec<PathBuf>> {
    let format = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    // SAFETY: the medium is a list of files, as asked for, and is released once.
    unsafe {
        let mut medium = data.GetData(&format)?;
        let list = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(list, u32::MAX, None);
        let path = |index| {
            let mut path = vec![0; DragQueryFileW(list, index, None) as usize + 1];
            let length = DragQueryFileW(list, index, Some(&mut path)) as usize;
            OsString::from_wide(&path[..length]).into()
        };
        let paths = (0..count).map(path).collect();
        ReleaseStgMedium(&mut medium);
        Ok(paths)
    }
}

fn items(data: &IDataObject) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    // SAFETY: the names are ended by a zero and freed once.
    unsafe {
        let items: IShellItemArray = SHCreateShellItemArrayFromDataObject(data)?;
        for index in 0..items.GetCount()? {
            // Not everything in Explorer is a file.
            if let Ok(name) = items.GetItemAt(index)?.GetDisplayName(SIGDN_FILESYSPATH) {
                paths.push(OsString::from_wide(name.as_wide()).into());
                CoTaskMemFree(Some(name.0 as _));
            }
        }
    }
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use windows::Win32::System::Ole::{DROPEFFECT_LINK, DROPEFFECT_MOVE, OleInitialize};
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName};
    use windows::core::HSTRING;

    use super::*;

    #[test]
    fn a_dropped_file_is_answered_with_copy_and_nothing_else() {
        unsafe { OleInitialize(None).unwrap() };
        let test = crate::testing::ctx("window-files");
        let file = test.file("Ein Mod ü.dll", "mod");
        let data: IDataObject = unsafe {
            let name = HSTRING::from(file.as_path());
            let item: IShellItem = SHCreateItemFromParsingName(&name, None).unwrap();
            item.BindToHandler(None, &BHID_DataObject).unwrap()
        };
        // Both ways to read the file.
        let same = |paths: Vec<PathBuf>| {
            assert_eq!(paths.len(), 1);
            assert_eq!(paths[0].file_name(), file.file_name());
        };
        same(listed(&data).unwrap());
        same(items(&data).unwrap());

        let told = Rc::new(RefCell::new(Vec::new()));
        let tell = {
            let told = told.clone();
            move |event| {
                told.borrow_mut().push(match event {
                    DragDropEvent::Enter { paths, .. } => ("enter", paths.len()),
                    DragDropEvent::Drop { paths, .. } => ("drop", paths.len()),
                    _ => ("leave", 0),
                });
            }
        };
        let target: IDropTarget = Target::new(tell).into();
        let (keys, at) = (MODIFIERKEYS_FLAGS(0), POINTL::default());
        let all = DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK;
        let step = |step: &str, offered: DROPEFFECT| unsafe {
            let mut effect = offered;
            match step {
                "enter" => target.DragEnter(&data, keys, at, &mut effect),
                "over" => target.DragOver(keys, at, &mut effect),
                _ => target.Drop(&data, keys, at, &mut effect),
            }
            .unwrap();
            effect
        };

        for part in ["enter", "over", "drop"] {
            assert_eq!(step(part, all), DROPEFFECT_COPY, "{part}");
        }
        assert_eq!(told.take(), [("enter", 1), ("drop", 1)]);

        // A program that only gives its file away keeps it.
        for part in ["enter", "over", "drop"] {
            assert_eq!(step(part, DROPEFFECT_MOVE), DROPEFFECT_NONE, "{part}");
        }
        assert_eq!(told.take(), []);

        // A drag whose program is gone ends when the next one comes.
        step("enter", all);
        step("enter", all);
        unsafe { target.DragLeave().unwrap() };
        unsafe { target.DragLeave().unwrap() };
        let twice = [("enter", 1), ("leave", 0), ("enter", 1), ("leave", 0)];
        assert_eq!(told.take(), twice);
    }
}
