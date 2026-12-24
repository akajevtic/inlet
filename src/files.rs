use std::io::ErrorKind;
use std::path::Path;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::{fs, thread};

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, ShellExecuteExW,
};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL, WM_APP};
use windows::core::{HSTRING, PCWSTR};

use crate::layout::Page;
use crate::picture::{self, Picture};
use crate::vault;

pub const WM_FILES: u32 = WM_APP + 6;
pub const MOST: usize = 100;
const STORE: &str = "files.txt";
const DAMAGED: &str = "files.damaged.txt";
const SHELF: &str = "shelf";
const LAUNCH: &str = "launch";
const HIDDEN_ENDINGS: [&str; 3] = ["lnk", "url", "exe"];

pub enum Look {
    Unknown,
    Loading,
    Missing,
    Ready(Picture),
}

pub struct Item {
    pub path: String,
    pub name: String,
    pub look: Look,
}

impl Item {
    fn new(path: &str) -> Self {
        let place = Path::new(path);
        let ending = place.extension().unwrap_or_default().to_string_lossy().to_lowercase();
        let name = if HIDDEN_ENDINGS.contains(&ending.as_str()) {
            place.file_stem()
        } else {
            place.file_name()
        };
        let name = name.map_or(path.into(), |name| name.to_string_lossy().into_owned());
        Self { path: path.into(), name, look: Look::Unknown }
    }
}

pub struct Files {
    window: isize,
    looks: Sender<(String, Look)>,
    inbox: Receiver<(String, Look)>,
    shelf: Vec<Item>,
    launch: Vec<Item>,
}

impl Files {
    pub fn new(hwnd: HWND) -> Self {
        let (looks, inbox) = channel();
        let (shelf, launch) = load();
        Self { window: hwnd.0 as isize, looks, inbox, shelf, launch }
    }

    pub fn list(&self, page: Page) -> &[Item] {
        match page {
            Page::Shelf => &self.shelf,
            Page::Launch => &self.launch,
            _ => &[],
        }
    }

    fn list_mut(&mut self, page: Page) -> &mut Vec<Item> {
        if page == Page::Launch { &mut self.launch } else { &mut self.shelf }
    }

    pub fn add(&mut self, page: Page, paths: &[String]) {
        add(self.list_mut(page), paths);
        self.save();
    }

    pub fn remove(&mut self, page: Page, index: usize) {
        self.list_mut(page).remove(index);
        self.save();
    }

    pub fn clear(&mut self, page: Page) {
        self.list_mut(page).clear();
        self.save();
    }

    fn save(&self) {
        let _ = vault::place(STORE).and_then(|path| {
            let fresh = path.with_extension("new");
            fs::write(&fresh, write(&self.shelf, &self.launch))?;
            fs::rename(fresh, path)
        });
    }

    pub fn show(&mut self, page: Page, icon: u32) {
        let mut wanted = Vec::new();
        for item in self.list_mut(page).iter_mut().filter(|item| matches!(item.look, Look::Unknown))
        {
            item.look = Look::Loading;
            wanted.push(item.path.clone());
        }
        if wanted.is_empty() {
            return;
        }
        let (window, looks) = (self.window, self.looks.clone());
        thread::spawn(move || unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            for path in wanted {
                let look = picture::icon(&path, icon).map_or(Look::Missing, Look::Ready);
                let _ = looks.send((path, look));
                let _ = PostMessageW(Some(HWND(window as _)), WM_FILES, WPARAM(0), LPARAM(0));
            }
            CoUninitialize();
        });
    }

    pub fn receive(&mut self) {
        while let Ok((path, look)) = self.inbox.try_recv() {
            let mut items = self.shelf.iter_mut().chain(&mut self.launch);
            let waiting =
                |item: &&mut Item| matches!(item.look, Look::Loading) && item.path == path;
            if let Some(item) = items.find(waiting) {
                item.look = look;
            }
        }
    }

    pub fn forget_looks(&mut self) {
        for item in self.shelf.iter_mut().chain(&mut self.launch) {
            item.look = Look::Unknown;
        }
    }
}

pub fn open(path: String) {
    thread::spawn(move || unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let folder = Path::new(&path).parent().map(|folder| HSTRING::from(folder.as_os_str()));
        let file = HSTRING::from(path);
        let _ = ShellExecuteExW(&mut SHELLEXECUTEINFOW {
            cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpFile: PCWSTR(file.as_ptr()),
            lpDirectory: folder.as_ref().map_or(PCWSTR::null(), |folder| PCWSTR(folder.as_ptr())),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        });
        CoUninitialize();
    });
}

fn add(items: &mut Vec<Item>, paths: &[String]) {
    for path in paths {
        let known = items.iter().any(|item| item.path.to_lowercase() == path.to_lowercase());
        if !known && items.len() < MOST {
            items.push(Item::new(path));
        }
    }
}

fn load() -> (Vec<Item>, Vec<Item>) {
    let Ok(path) = vault::place(STORE) else { return Default::default() };
    let text = match fs::read(&path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Default::default(),
        read => read.ok().and_then(|bytes| String::from_utf8(bytes).ok()),
    };
    text.and_then(|text| parse(&text)).unwrap_or_else(|| {
        let _ = fs::copy(&path, path.with_file_name(DAMAGED));
        Default::default()
    })
}

fn write(shelf: &[Item], launch: &[Item]) -> String {
    let line = |kind: &str, item: &Item| format!("{kind}\t{}\n", item.path);
    let shelf = shelf.iter().map(|item| line(SHELF, item));
    shelf.chain(launch.iter().map(|item| line(LAUNCH, item))).collect()
}

fn parse(text: &str) -> Option<(Vec<Item>, Vec<Item>)> {
    let (mut shelf, mut launch) = (Vec::new(), Vec::new());
    for line in text.lines() {
        match line.split_once('\t')? {
            (SHELF, path) => shelf.push(Item::new(path)),
            (LAUNCH, path) => launch.push(Item::new(path)),
            _ => return None,
        }
    }
    Some((shelf, launch))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| item.path.as_str()).collect()
    }

    #[test]
    fn saved_files_come_back() {
        let shelf = [Item::new("C:\\a b\\ж.txt"), Item::new("D:\\")];
        let launch = [Item::new("C:\\Tool.exe")];
        let (first, second) = parse(&write(&shelf, &launch)).unwrap();
        assert_eq!(paths(&first), ["C:\\a b\\ж.txt", "D:\\"]);
        assert_eq!(paths(&second), ["C:\\Tool.exe"]);
        assert!(parse("").is_some_and(|(shelf, launch)| shelf.is_empty() && launch.is_empty()));
    }

    #[test]
    fn damaged_store_is_refused() {
        assert!(parse("shelf C:\\a.txt").is_none());
        assert!(parse("shelf\tC:\\a.txt\nother\tC:\\b.txt").is_none());
    }

    #[test]
    fn names_are_short() {
        let name = |path| Item::new(path).name;
        assert_eq!(name("C:\\a\\notes.txt"), "notes.txt");
        assert_eq!(name("C:\\a\\Editor.lnk"), "Editor");
        assert_eq!(name("C:\\a\\Tool.EXE"), "Tool");
        assert_eq!(name("C:\\Projects"), "Projects");
        assert_eq!(name("C:\\"), "C:\\");
    }

    #[test]
    fn the_same_file_is_added_once_and_the_list_is_limited() {
        let mut items = Vec::new();
        add(&mut items, &["C:\\a.txt".into(), "c:\\A.TXT".into()]);
        assert_eq!(items.len(), 1);
        let many: Vec<String> = (0..200).map(|index| format!("C:\\{index}")).collect();
        add(&mut items, &many);
        assert_eq!(items.len(), MOST);
    }
}
