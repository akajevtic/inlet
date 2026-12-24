use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use windows::Win32::Foundation::{HWND, POINT, POINTL};
use windows::Win32::System::Com::{DVASPECT_CONTENT, FORMATETC, IDataObject, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_NONE, IDropTarget,
    IDropTarget_Impl, RegisterDragDrop, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{
    BHID_DataObject, DragQueryFileW, HDROP, IShellItem, SHCreateItemFromParsingName, SHDoDragDrop,
};
use windows::core::{HSTRING, Ref, Result, implement};

const FILES: FORMATETC = FORMATETC {
    cfFormat: CF_HDROP.0,
    ptd: std::ptr::null_mut(),
    dwAspect: DVASPECT_CONTENT.0,
    lindex: -1,
    tymed: TYMED_HGLOBAL.0 as u32,
};

#[implement(IDropTarget)]
struct Target {
    effect: AtomicU32,
}

pub fn accept(hwnd: HWND) -> Result<()> {
    let target: IDropTarget = Target { effect: AtomicU32::new(DROPEFFECT_NONE.0) }.into();
    unsafe { RegisterDragDrop(hwnd, &target) }
}

pub fn carry_out(hwnd: HWND, path: &str) -> Result<()> {
    unsafe {
        let item: IShellItem = SHCreateItemFromParsingName(&HSTRING::from(path), None)?;
        let data: IDataObject = item.BindToHandler(None, &BHID_DataObject)?;
        SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_LINK)?;
        Ok(())
    }
}

impl Target_Impl {
    unsafe fn answer(&self, effect: *mut DROPEFFECT) {
        if let Some(effect) = unsafe { effect.as_mut() } {
            *effect = DROPEFFECT(self.effect.load(Relaxed));
        }
    }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe {
            let holds_files = data.as_ref().is_some_and(|data| data.QueryGetData(&FILES).is_ok());
            let offered = effect.as_ref().map_or(DROPEFFECT_NONE, |effect| harmless(*effect));
            let welcome =
                holds_files && offered != DROPEFFECT_NONE && crate::files_arrive(point(at));
            self.effect.store(if welcome { offered.0 } else { DROPEFFECT_NONE.0 }, Relaxed);
            self.answer(effect);
        }
        Ok(())
    }

    fn DragOver(&self, _: MODIFIERKEYS_FLAGS, at: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        if self.effect.load(Relaxed) != DROPEFFECT_NONE.0 {
            crate::files_arrive(point(at));
        }
        unsafe { self.answer(effect) };
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        if self.effect.swap(DROPEFFECT_NONE.0, Relaxed) != DROPEFFECT_NONE.0 {
            crate::files_leave();
        }
        Ok(())
    }

    fn Drop(
        &self,
        data: Ref<IDataObject>,
        _: MODIFIERKEYS_FLAGS,
        at: &POINTL,
        effect: *mut DROPEFFECT,
    ) -> Result<()> {
        unsafe { self.answer(effect) };
        if self.effect.swap(DROPEFFECT_NONE.0, Relaxed) != DROPEFFECT_NONE.0 {
            let paths = data.as_ref().and_then(|data| unsafe { paths(data) }.ok());
            crate::files_dropped(point(at), &paths.unwrap_or_default());
        }
        Ok(())
    }
}

fn point(at: &POINTL) -> POINT {
    POINT { x: at.x, y: at.y }
}

fn harmless(offered: DROPEFFECT) -> DROPEFFECT {
    [DROPEFFECT_COPY, DROPEFFECT_LINK]
        .into_iter()
        .find(|effect| offered.0 & effect.0 != 0)
        .unwrap_or(DROPEFFECT_NONE)
}

unsafe fn paths(data: &IDataObject) -> Result<Vec<String>> {
    unsafe {
        let mut medium = data.GetData(&FILES)?;
        let files = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(files, u32::MAX, None);
        let paths = (0..count)
            .map(|index| {
                let mut path = vec![0; DragQueryFileW(files, index, None) as usize + 1];
                let length = DragQueryFileW(files, index, Some(&mut path)) as usize;
                String::from_utf16_lossy(&path[..length])
            })
            .filter(|path| !path.is_empty())
            .collect();
        ReleaseStgMedium(&mut medium);
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::System::Ole::DROPEFFECT_MOVE;

    use super::*;

    #[test]
    fn originals_are_never_moved() {
        assert_eq!(harmless(DROPEFFECT_COPY | DROPEFFECT_MOVE), DROPEFFECT_COPY);
        assert_eq!(harmless(DROPEFFECT_LINK | DROPEFFECT_MOVE), DROPEFFECT_LINK);
        assert_eq!(harmless(DROPEFFECT_MOVE), DROPEFFECT_NONE);
    }
}
