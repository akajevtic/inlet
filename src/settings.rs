use std::fmt::Write;

use crate::clock::ZONES;
use crate::layout::Page;
use crate::store;

const STORE: &str = "settings.txt";
const SHOWN: &str = "shown";
const HIDDEN: &str = "hidden";

#[derive(Clone, Debug, PartialEq)]
pub enum Spot {
    Here,
    City { name: String, latitude: f64, longitude: f64 },
}

impl Spot {
    pub fn name(&self) -> &str {
        match self {
            Self::Here => "My location",
            Self::City { name, .. } => name,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Card {
    Weather,
    Clock,
    Battery,
}

impl Card {
    const ALL: [Self; 3] = [Self::Weather, Self::Clock, Self::Battery];

    fn name(self) -> &'static str {
        match self {
            Self::Weather => "weather",
            Self::Clock => "clock",
            Self::Battery => "battery",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub pages: Vec<(Page, bool)>,
    pub spot: Option<Spot>,
    pub cards: [Card; 2],
    pub zones: [usize; 3],
}

impl Default for Settings {
    fn default() -> Self {
        let movable = Page::ALL.into_iter().filter(|page| *page != Page::Settings);
        Self {
            pages: movable.map(|page| (page, true)).collect(),
            spot: None,
            cards: [Card::Weather, Card::Clock],
            zones: [0, 1, 2],
        }
    }
}

impl Settings {
    pub fn load() -> Self {
        store::load(STORE, parse).unwrap_or_default()
    }

    pub fn save(&self) {
        let _ = store::save(STORE, &self.write());
    }

    pub fn visible(&self) -> Vec<Page> {
        let shown = self.pages.iter().filter(|(_, shown)| *shown).map(|(page, _)| *page);
        shown.chain([Page::Settings]).collect()
    }

    pub fn move_page(&mut self, from: usize, to: usize) {
        let page = self.pages.remove(from);
        self.pages.insert(to, page);
    }

    pub fn swap_card(&mut self, slot: usize) {
        if let Some(card) = Card::ALL.into_iter().find(|card| !self.cards.contains(card)) {
            self.cards[slot] = card;
        }
    }

    fn write(&self) -> String {
        let mut text = String::new();
        for (page, shown) in &self.pages {
            let state = if *shown { SHOWN } else { HIDDEN };
            let _ = writeln!(text, "page\t{}\t{state}", page.name());
        }
        match &self.spot {
            Some(Spot::Here) => text.push_str("here\n"),
            Some(Spot::City { name, latitude, longitude }) => {
                let _ = writeln!(text, "city\t{name}\t{latitude}\t{longitude}");
            }
            None => {}
        }
        let _ = writeln!(text, "cards\t{}", self.cards.map(Card::name).join("\t"));
        let _ = writeln!(text, "zones\t{}", self.zones.map(|zone| ZONES[zone].0).join("\t"));
        text
    }
}

fn parse(text: &str) -> Option<Settings> {
    let mut settings = Settings { pages: Vec::new(), ..Settings::default() };
    let card = |name: &str| Card::ALL.into_iter().find(|card| card.name() == name);
    let zone = |name: &str| ZONES.iter().position(|zone| zone.0 == name);
    for line in text.lines() {
        match line.split('\t').collect::<Vec<_>>()[..] {
            ["page", name, state @ (SHOWN | HIDDEN)] => {
                let page = Page::ALL.into_iter().find(|page| page.name() == name)?;
                if page == Page::Settings || settings.pages.iter().any(|(known, _)| *known == page)
                {
                    return None;
                }
                settings.pages.push((page, state == SHOWN));
            }
            ["here"] => settings.spot = Some(Spot::Here),
            ["city", name, latitude, longitude] => {
                let (latitude, longitude) = (latitude.parse().ok()?, longitude.parse().ok()?);
                if !(-90.0..=90.0).contains(&latitude) || !(-180.0..=180.0).contains(&longitude) {
                    return None;
                }
                settings.spot = Some(Spot::City { name: name.into(), latitude, longitude });
            }
            ["cards", first, second] if first != second => {
                settings.cards = [card(first)?, card(second)?];
            }
            ["zones", first, second, third] => {
                settings.zones = [zone(first)?, zone(second)?, zone(third)?];
            }
            _ => return None,
        }
    }
    for page in Settings::default().pages {
        if !settings.pages.iter().any(|(known, _)| *known == page.0) {
            settings.pages.push(page);
        }
    }
    Some(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_come_back() {
        let mut settings = Settings::default();
        settings.move_page(0, 3);
        settings.pages[1].1 = false;
        settings.cards = [Card::Battery, Card::Weather];
        settings.zones = [5, 5, 0];
        for spot in [
            None,
            Some(Spot::Here),
            Some(Spot::City { name: "São Paulo".into(), latitude: -23.55, longitude: -46.64 }),
        ] {
            settings.spot = spot;
            assert_eq!(parse(&settings.write()), Some(settings.clone()));
        }
        assert_eq!(parse(""), Some(Settings::default()));
    }

    #[test]
    fn damaged_settings_are_refused() {
        for text in [
            "nonsense",
            "page\tMusic",
            "page\tMusic\tshown\npage\tMusic\thidden",
            "page\tSettings\thidden",
            "city\tNowhere\tNaN\t10",
            "city\tNowhere\t95\t10",
            "cards\tclock\tclock",
            "zones\tAtlantis\tTokyo\tParis",
        ] {
            assert_eq!(parse(text), None, "{text}");
        }
    }

    #[test]
    fn settings_page_is_always_there() {
        let mut settings = Settings::default();
        for page in &mut settings.pages {
            page.1 = false;
        }
        assert_eq!(settings.visible(), [Page::Settings]);
    }

    #[test]
    fn a_card_changes_to_the_one_not_shown() {
        let mut settings = Settings::default();
        settings.swap_card(0);
        assert_eq!(settings.cards, [Card::Battery, Card::Clock]);
        settings.swap_card(1);
        assert_eq!(settings.cards, [Card::Battery, Card::Weather]);
    }
}
