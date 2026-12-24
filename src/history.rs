use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::DataExchange::AddClipboardFormatListener;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::clipboard::{self, Copied};
use crate::picture::{self, Picture};

pub const WM_CLIPBOARD: u32 = WM_APP + 5;
const LONGEST: usize = 20;
const LARGEST: usize = 32 << 20;

#[derive(PartialEq)]
pub enum Content {
    Text(String),
    Image(Arc<Vec<u8>>),
}

pub struct Clip {
    pub content: Content,
    pub preview: Option<Picture>,
}

impl Clip {
    fn weight(&self) -> usize {
        match &self.content {
            Content::Text(text) => text.len(),
            Content::Image(file) => file.len(),
        }
    }
}

enum Job {
    Capture,
    Restore(Arc<Vec<u8>>),
}

enum Event {
    Captured(Clip),
    Restored(bool),
}

pub struct History {
    hwnd: HWND,
    jobs: Sender<Job>,
    inbox: Receiver<Event>,
    pub clips: Vec<Clip>,
    pub copied: bool,
}

impl History {
    pub fn new(hwnd: HWND, preview: (u32, u32)) -> Self {
        let (jobs, orders) = channel();
        let (events, inbox) = channel();
        let window = hwnd.0 as isize;
        thread::spawn(move || {
            let hwnd = HWND(window as _);
            unsafe {
                let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            }
            for job in orders {
                let event = match job {
                    Job::Capture => capture(hwnd, preview).map(Event::Captured),
                    Job::Restore(file) => {
                        Some(Event::Restored(clipboard::write_image(hwnd, &file).is_ok()))
                    }
                };
                if let Some(event) = event {
                    let _ = events.send(event);
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_CLIPBOARD, WPARAM(0), LPARAM(0));
                    }
                }
            }
        });
        unsafe {
            let _ = AddClipboardFormatListener(hwnd);
        }
        Self { hwnd, jobs, inbox, clips: Vec::new(), copied: false }
    }

    pub fn changed(&self) {
        let _ = self.jobs.send(Job::Capture);
    }

    pub fn receive(&mut self) {
        while let Ok(event) = self.inbox.try_recv() {
            match event {
                Event::Captured(clip) => insert(&mut self.clips, clip),
                Event::Restored(copied) => self.copied = copied,
            }
        }
    }

    pub fn copy(&mut self, index: usize) {
        let clip = self.clips.remove(index);
        self.copied = match &clip.content {
            Content::Text(text) => clipboard::write_exactly(self.hwnd, text).is_ok(),
            Content::Image(file) => {
                let _ = self.jobs.send(Job::Restore(file.clone()));
                false
            }
        };
        self.clips.insert(0, clip);
    }
}

fn capture(hwnd: HWND, room: (u32, u32)) -> Option<Clip> {
    let file = match clipboard::capture(hwnd)? {
        Copied::Text(text) => return Some(Clip { content: Content::Text(text), preview: None }),
        Copied::Image(file) => file,
    };
    let (preview, png) = picture::with_image(&file, |factory, image| {
        let size = picture::fit(picture::size(image)?, room);
        let png = if file.starts_with(b"BM") { Some(picture::png(factory, image)?) } else { None };
        Ok((picture::scaled(factory, image, size)?, png))
    })
    .ok()?;
    let content = Content::Image(Arc::new(png.unwrap_or(file)));
    Some(Clip { content, preview: Some(preview) })
}

fn insert(clips: &mut Vec<Clip>, clip: Clip) {
    if clip.weight() > LARGEST {
        return;
    }
    clips.retain(|known| known.content != clip.content);
    clips.insert(0, clip);
    let mut total = 0;
    let kept = clips.iter().take(LONGEST).take_while(|clip| {
        total += clip.weight();
        total <= LARGEST
    });
    clips.truncate(kept.count());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Clip {
        Clip { content: Content::Text(text.into()), preview: None }
    }

    fn image(size: usize, value: u8) -> Clip {
        Clip { content: Content::Image(Arc::new(vec![value; size])), preview: None }
    }

    #[test]
    fn keeps_the_newest_twenty() {
        let mut clips = Vec::new();
        for index in 0..25 {
            insert(&mut clips, text(&index.to_string()));
        }
        assert_eq!(clips.len(), 20);
        assert!(clips[0].content == Content::Text("24".into()));
        assert!(clips[19].content == Content::Text("5".into()));
    }

    #[test]
    fn copying_the_same_again_moves_it_to_the_front() {
        let mut clips = Vec::new();
        for clip in [text("a"), image(3, 1), text("b"), text("a"), image(3, 1)] {
            insert(&mut clips, clip);
        }
        assert_eq!(clips.len(), 3);
        assert!(matches!(clips[0].content, Content::Image(_)));
        assert!(clips[1].content == Content::Text("a".into()));
    }

    #[test]
    fn large_images_push_out_the_oldest() {
        let mut clips = Vec::new();
        insert(&mut clips, text("old"));
        insert(&mut clips, image(LARGEST / 2, 1));
        insert(&mut clips, image(LARGEST / 2, 2));
        assert_eq!(clips.len(), 2);
        insert(&mut clips, image(LARGEST + 1, 3));
        assert_eq!(clips.len(), 2);
    }
}
