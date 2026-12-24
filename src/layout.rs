#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    pub fn grow(&self, by: f32) -> Self {
        Self::new(self.x - by, self.y - by, self.w + 2.0 * by, self.h + 2.0 * by)
    }

    pub fn mix(&self, to: &Self, t: f32) -> Self {
        Self::new(
            mix(self.x, to.x, t),
            mix(self.y, to.y, t),
            mix(self.w, to.w, t),
            mix(self.h, to.h, t),
        )
    }
}

pub fn mix(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Previous,
    Toggle,
    Next,
    Seek(f32),
    Volume(f32),
    Page(usize),
    Field,
    Send,
    CopyAnswer,
    NewChat,
    CopyTranslation,
    PreviousLanguage,
    NextLanguage,
    PasteKey,
    GetKey,
    Start(u64),
    PauseTimer,
    CancelTimer,
    Item(usize),
    Clear,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Page {
    Music,
    Lyrics,
    Ask,
    Translate,
    Focus,
    Shelf,
    Clipboard,
    Launch,
}

impl Page {
    pub const ALL: [Page; 8] = [
        Page::Music,
        Page::Lyrics,
        Page::Ask,
        Page::Translate,
        Page::Focus,
        Page::Shelf,
        Page::Clipboard,
        Page::Launch,
    ];

    pub fn size(self) -> (f32, f32) {
        match self {
            Page::Music => (420.0, 181.0),
            Page::Lyrics => (456.0, 181.0),
            Page::Focus => (420.0, 181.0),
            _ => WIDEST,
        }
    }

    pub fn grid(self) -> Option<&'static Grid> {
        match self {
            Page::Shelf | Page::Launch => Some(&TILES),
            Page::Clipboard => Some(&CARDS),
            _ => None,
        }
    }

    pub fn field(self) -> Option<Rect> {
        match self {
            Page::Ask => Some(ASK_INPUT),
            Page::Translate => Some(SOURCE_TEXT),
            _ => None,
        }
    }

    pub fn player(self) -> Option<&'static Player> {
        match self {
            Page::Music => Some(&PLAYER),
            Page::Lyrics => Some(&SMALL_PLAYER),
            _ => None,
        }
    }
}

pub struct Player {
    pub art: Rect,
    pub title: Rect,
    pub artist: Rect,
    pub elapsed: Rect,
    pub remaining: Rect,
    pub seek: Rect,
    pub previous: Rect,
    pub toggle: Rect,
    pub next: Rect,
}

pub struct Grid {
    columns: usize,
    cell: (f32, f32),
}

impl Grid {
    pub fn place(&self, index: usize, scroll: f32) -> Rect {
        let (column, row) = (index % self.columns, index / self.columns);
        let (w, h) = self.cell;
        Rect::new(LIST.x + column as f32 * w, LIST.y + row as f32 * h - scroll, w, h)
    }

    pub fn index(&self, scroll: f32, x: f32, y: f32) -> Option<usize> {
        if !LIST.contains(x, y) {
            return None;
        }
        let column = ((x - LIST.x) / self.cell.0) as usize;
        let row = ((y - LIST.y + scroll) / self.cell.1) as usize;
        Some(row * self.columns + column.min(self.columns - 1))
    }

    pub fn room(&self, count: usize) -> f32 {
        (count.div_ceil(self.columns) as f32 * self.cell.1 - LIST.h).max(0.0)
    }
}

pub const TILES: Grid = Grid { columns: 6, cell: (68.0, 62.0) };
pub const CARDS: Grid = Grid { columns: 3, cell: (136.0, 62.0) };
pub const LIST: Rect = Rect::new(24.0, 40.0, 408.0, 124.0);
pub const LIST_TITLE: Rect = Rect::new(28.0, 13.0, 90.0, 22.0);
pub const LIST_NOTE: Rect = Rect::new(108.0, 14.0, 240.0, 22.0);
pub const EMPTY_TITLE: Rect = Rect::new(20.0, 66.0, 416.0, 24.0);
pub const EMPTY_NOTE: Rect = Rect::new(20.0, 91.0, 416.0, 20.0);
pub const CLEAR: Rect = Rect::new(364.0, 13.0, 64.0, 22.0);
pub const ICON: f32 = 32.0;
pub const PREVIEW: (f32, f32) = (116.0, 42.0);
pub const DROP_ZONES: [(Rect, Page); 2] = [
    (Rect::new(20.0, 18.0, 202.0, 146.0), Page::Shelf),
    (Rect::new(234.0, 18.0, 202.0, 146.0), Page::Launch),
];

pub fn drop_zone(x: f32) -> Page {
    if x < WIDEST.0 / 2.0 { Page::Shelf } else { Page::Launch }
}

pub const WIDEST: (f32, f32) = (456.0, 200.0);
pub const GAP: f32 = 8.0;
pub const IDLE: (f32, f32) = (156.0, 30.0);
pub const PLAYING: (f32, f32) = (200.0, 30.0);
pub const OPEN_RADIUS: f32 = 32.0;
pub const CLOSED_RADIUS: f32 = 13.0;
pub const CLOSED_EAR: f32 = 6.0;
pub const OVERSHOOT: f32 = 24.0;

pub const HEADER: Rect = Rect::new(60.0, 19.0, 300.0, 20.0);
pub const BARS: Rect = Rect::new(359.0, 21.0, 21.0, 16.0);
pub const PLAYER: Player = Player {
    art: Rect::new(11.0, 37.0, 65.0, 65.0),
    title: Rect::new(93.0, 63.0, 313.0, 22.0),
    artist: Rect::new(93.0, 83.0, 313.0, 18.0),
    elapsed: Rect::new(14.0, 112.0, 52.0, 18.0),
    remaining: Rect::new(350.0, 112.0, 56.0, 18.0),
    seek: Rect::new(69.0, 119.0, 276.0, 4.0),
    previous: Rect::new(143.0, 132.0, 34.0, 34.0),
    toggle: Rect::new(193.0, 132.0, 34.0, 34.0),
    next: Rect::new(243.0, 132.0, 34.0, 34.0),
};
pub const SMALL_PLAYER: Player = Player {
    art: Rect::new(18.0, 30.0, 50.0, 50.0),
    title: Rect::new(80.0, 34.0, 116.0, 22.0),
    artist: Rect::new(80.0, 54.0, 116.0, 18.0),
    elapsed: Rect::new(18.0, 90.0, 44.0, 18.0),
    remaining: Rect::new(146.0, 90.0, 50.0, 18.0),
    seek: Rect::new(60.0, 97.0, 88.0, 4.0),
    previous: Rect::new(40.0, 114.0, 34.0, 34.0),
    toggle: Rect::new(90.0, 114.0, 34.0, 34.0),
    next: Rect::new(140.0, 114.0, 34.0, 34.0),
};
pub const VOLUME_ICON: Rect = Rect::new(304.0, 140.0, 18.0, 18.0);
pub const VOLUME: Rect = Rect::new(328.0, 147.0, 78.0, 4.0);

pub const LYRICS_RULE: Rect = Rect::new(212.0, 22.0, 1.0, 136.0);
pub const LYRICS: Rect = Rect::new(228.0, 14.0, 212.0, 150.0);

pub const FOCUS_TITLE: Rect = Rect::new(20.0, 35.0, 380.0, 24.0);
pub const FOCUS_NOTE: Rect = Rect::new(20.0, 59.0, 380.0, 20.0);
pub const PRESETS: [(Rect, u64); 3] = [
    (Rect::new(72.0, 99.0, 84.0, 30.0), 15),
    (Rect::new(168.0, 99.0, 84.0, 30.0), 25),
    (Rect::new(264.0, 99.0, 84.0, 30.0), 50),
];
pub const FOCUS_TIME: Rect = Rect::new(20.0, 31.0, 380.0, 46.0);
pub const FOCUS_BAR: Rect = Rect::new(110.0, 87.0, 200.0, 4.0);
pub const PAUSE_TIMER: Rect = Rect::new(120.0, 107.0, 84.0, 30.0);
pub const CANCEL_TIMER: Rect = Rect::new(216.0, 107.0, 84.0, 30.0);

pub const ASK_ICON: Rect = Rect::new(16.0, 15.0, 20.0, 20.0);
pub const ASK_INPUT: Rect = Rect::new(44.0, 13.0, 352.0, 24.0);
pub const SEND: Rect = Rect::new(408.0, 9.0, 32.0, 32.0);
pub const RULE: Rect = Rect::new(20.0, 49.0, 416.0, 1.0);
pub const ANSWER: Rect = Rect::new(24.0, 58.0, 408.0, 102.0);
pub const QUESTION_HEIGHT: f32 = 34.0;
pub const HINT: Rect = Rect::new(24.0, 166.0, 150.0, 20.0);
pub const COPY: Rect = Rect::new(296.0, 164.0, 56.0, 22.0);
pub const NEW_CHAT: Rect = Rect::new(358.0, 164.0, 76.0, 22.0);

pub const SOURCE_PILL: Rect = Rect::new(14.0, 14.0, 208.0, 22.0);
pub const TARGET_PILL: Rect = Rect::new(234.0, 14.0, 208.0, 22.0);
pub const PREVIOUS_LANGUAGE: Rect = Rect::new(234.0, 14.0, 28.0, 22.0);
pub const NEXT_LANGUAGE: Rect = Rect::new(414.0, 14.0, 28.0, 22.0);
pub const SOURCE_BOX: Rect = Rect::new(14.0, 42.0, 208.0, 118.0);
pub const RESULT_BOX: Rect = Rect::new(234.0, 42.0, 208.0, 118.0);
pub const SOURCE_TEXT: Rect = Rect::new(24.0, 50.0, 188.0, 82.0);
pub const RESULT_TEXT: Rect = Rect::new(244.0, 50.0, 188.0, 82.0);
pub const COUNTER: Rect = Rect::new(112.0, 138.0, 100.0, 16.0);
pub const COPY_RESULT: Rect = Rect::new(380.0, 134.0, 54.0, 20.0);
pub const TRANSLATE_HINT: Rect = Rect::new(24.0, 163.0, 408.0, 18.0);

pub const KEY_TITLE: Rect = Rect::new(28.0, 38.0, 400.0, 24.0);
pub const KEY_NOTE: Rect = Rect::new(28.0, 66.0, 400.0, 40.0);
pub const PASTE_KEY: Rect = Rect::new(130.0, 118.0, 92.0, 28.0);
pub const GET_KEY: Rect = Rect::new(234.0, 118.0, 92.0, 28.0);
const DOT_CELL: f32 = 14.0;

pub fn dot(page: Page, index: usize) -> Rect {
    let (width, height) = page.size();
    let left = (width - DOT_CELL * Page::ALL.len() as f32) / 2.0;
    Rect::new(left + DOT_CELL * index as f32, height - 14.0, DOT_CELL, 12.0)
}

pub fn along(track: &Rect, x: f32) -> f32 {
    ((x - track.x) / track.w).clamp(0.0, 1.0)
}

pub fn hit(page: Page, ready: bool, x: f32, y: f32) -> Option<Hit> {
    if let Some(index) = (0..Page::ALL.len()).find(|index| dot(page, *index).contains(x, y)) {
        return Some(Hit::Page(index));
    }
    if let Some(player) = page.player() {
        if player.seek.grow(8.0).contains(x, y) {
            return Some(Hit::Seek(along(&player.seek, x)));
        }
        if page == Page::Music && VOLUME.grow(10.0).contains(x, y) {
            return Some(Hit::Volume(along(&VOLUME, x)));
        }
        return [
            (player.previous, Hit::Previous),
            (player.toggle, Hit::Toggle),
            (player.next, Hit::Next),
        ]
        .into_iter()
        .find_map(|(place, hit)| place.contains(x, y).then_some(hit));
    }
    if page == Page::Focus && !ready {
        let preset = PRESETS.iter().find(|(place, _)| place.contains(x, y));
        return preset.map(|(_, minutes)| Hit::Start(*minutes));
    }
    let buttons: &[(Rect, Hit)] = match page {
        Page::Shelf | Page::Clipboard => &[(CLEAR, Hit::Clear)],
        Page::Launch => &[],
        Page::Focus => &[(PAUSE_TIMER, Hit::PauseTimer), (CANCEL_TIMER, Hit::CancelTimer)],
        _ if !ready => &[(PASTE_KEY, Hit::PasteKey), (GET_KEY, Hit::GetKey)],
        Page::Ask => &[
            (SEND, Hit::Send),
            (ASK_INPUT, Hit::Field),
            (COPY, Hit::CopyAnswer),
            (NEW_CHAT, Hit::NewChat),
        ],
        Page::Translate => &[
            (PREVIOUS_LANGUAGE, Hit::PreviousLanguage),
            (NEXT_LANGUAGE, Hit::NextLanguage),
            (SOURCE_BOX, Hit::Field),
            (COPY_RESULT, Hit::CopyTranslation),
        ],
        Page::Music | Page::Lyrics => &[],
    };
    buttons.iter().find(|(place, _)| place.contains(x, y)).map(|(_, hit)| *hit)
}

pub fn time_text(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let (hours, minutes, seconds) = (total / 3600, total / 60 % 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn on(page: Page, rect: Rect) -> Option<Hit> {
        hit(page, true, rect.x + rect.w / 2.0, rect.y + rect.h / 2.0)
    }

    fn center(rect: Rect) -> Option<Hit> {
        on(Page::Music, rect)
    }

    #[test]
    fn controls_hit_their_centers() {
        assert_eq!(center(PLAYER.previous), Some(Hit::Previous));
        assert_eq!(center(PLAYER.toggle), Some(Hit::Toggle));
        assert_eq!(center(PLAYER.next), Some(Hit::Next));
        assert_eq!(center(PLAYER.seek), Some(Hit::Seek(0.5)));
        assert_eq!(center(VOLUME), Some(Hit::Volume(0.5)));
    }

    #[test]
    fn empty_area_hits_nothing() {
        assert_eq!(hit(Page::Music, true, 100.0, 150.0), None);
        assert_eq!(hit(Page::Music, true, 5.0, 5.0), None);
    }

    #[test]
    fn sliders_clamp_at_their_ends() {
        assert_eq!(hit(Page::Music, true, VOLUME.x - 5.0, VOLUME.y), Some(Hit::Volume(0.0)));
        assert_eq!(
            hit(Page::Music, true, VOLUME.x + VOLUME.w + 5.0, VOLUME.y),
            Some(Hit::Volume(1.0))
        );
    }

    #[test]
    fn pages_have_their_own_controls() {
        assert_eq!(on(Page::Ask, ASK_INPUT), Some(Hit::Field));
        assert_eq!(on(Page::Ask, SEND), Some(Hit::Send));
        assert_eq!(on(Page::Translate, SOURCE_TEXT), Some(Hit::Field));
        assert_eq!(on(Page::Translate, NEXT_LANGUAGE), Some(Hit::NextLanguage));
        for page in Page::ALL {
            for index in 0..Page::ALL.len() {
                assert_eq!(on(page, dot(page, index)), Some(Hit::Page(index)));
            }
        }
    }

    #[test]
    fn lyrics_page_controls_the_music() {
        assert_eq!(on(Page::Lyrics, SMALL_PLAYER.next), Some(Hit::Next));
        assert_eq!(on(Page::Lyrics, SMALL_PLAYER.seek), Some(Hit::Seek(0.5)));
        assert_eq!(on(Page::Lyrics, LYRICS), None);
    }

    #[test]
    fn focus_buttons_depend_on_the_timer() {
        let at = |ready, rect: Rect| hit(Page::Focus, ready, rect.x + 5.0, rect.y + 5.0);
        for (place, minutes) in PRESETS {
            assert_eq!(at(false, place), Some(Hit::Start(minutes)));
        }
        assert_eq!(at(true, PAUSE_TIMER), Some(Hit::PauseTimer));
        assert_eq!(at(true, CANCEL_TIMER), Some(Hit::CancelTimer));
    }

    #[test]
    fn without_a_key_only_key_buttons_work() {
        let at = |rect: Rect| hit(Page::Ask, false, rect.x + 5.0, rect.y + 5.0);
        assert_eq!(at(PASTE_KEY), Some(Hit::PasteKey));
        assert_eq!(at(GET_KEY), Some(Hit::GetKey));
        assert_eq!(at(ASK_INPUT), None);
    }

    #[test]
    fn list_items_are_found_where_they_are_drawn() {
        for grid in [&TILES, &CARDS] {
            for scroll in [0.0, 30.0] {
                for index in 0..grid.columns * 2 {
                    let place = grid.place(index, scroll);
                    let found = grid.index(scroll, place.x + 40.0, place.y + 35.0);
                    assert_eq!(found, Some(index));
                }
            }
        }
        assert_eq!(TILES.index(0.0, LIST.x + 5.0, LIST.y - 1.0), None);
        assert_eq!(on(Page::Clipboard, CLEAR), Some(Hit::Clear));
        assert_eq!(on(Page::Launch, CLEAR), None);
    }

    #[test]
    fn long_lists_scroll() {
        assert_eq!(TILES.room(12), 0.0);
        assert_eq!(TILES.room(13), 62.0);
        assert_eq!(CARDS.room(20), 310.0);
        assert_eq!(CARDS.room(0), 0.0);
    }

    #[test]
    fn dropped_files_go_to_the_side_under_the_pointer() {
        for (place, page) in DROP_ZONES {
            assert_eq!(drop_zone(place.x), page);
            assert_eq!(drop_zone(place.x + place.w), page);
        }
    }

    #[test]
    fn time_is_readable() {
        assert_eq!(time_text(0.0), "00:00");
        assert_eq!(time_text(59.9), "00:59");
        assert_eq!(time_text(60.0), "01:00");
        assert_eq!(time_text(3600.0), "1:00:00");
        assert_eq!(time_text(-4.0), "00:00");
    }
}
