use std::path::Path;
use std::{env, fs};

const ICON: &str = "assets/inlet.ico";
const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const ENGLISH: u16 = 0x0409;
const UNICODE: u16 = 1200;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    let icon = fs::read(ICON).unwrap();
    let count = u16::from_le_bytes([icon[4], icon[5]]);
    let mut resources = entry(0, 0, &[]);
    let mut group = icon[..6].to_vec();
    for id in 1..=count {
        let row = &icon[6 + 16 * (id as usize - 1)..][..16];
        let number = |at: usize| u32::from_le_bytes(row[at..at + 4].try_into().unwrap()) as usize;
        resources.extend(entry(RT_ICON, id, &icon[number(12)..][..number(8)]));
        group.extend(&row[..12]);
        group.extend(id.to_le_bytes());
    }
    resources.extend(entry(RT_GROUP_ICON, 1, &group));
    resources.extend(entry(RT_VERSION, 1, &version()));
    let file = Path::new(&env::var("OUT_DIR").unwrap()).join("inlet.res");
    fs::write(&file, resources).unwrap();
    println!("cargo:rustc-link-arg-bins={}", file.display());
}

fn entry(kind: u16, id: u16, data: &[u8]) -> Vec<u8> {
    let language = if kind == 0 { 0 } else { ENGLISH };
    let mut bytes = Vec::new();
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(32u32.to_le_bytes());
    for half in [0xFFFF, kind, 0xFFFF, id, 0, 0, 0, language, 0, 0, 0, 0] {
        bytes.extend(half.to_le_bytes());
    }
    bytes.extend(data);
    pad(&mut bytes);
    bytes
}

fn version() -> Vec<u8> {
    let text = env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts = text.split('.').map(|part| part.parse::<u32>().unwrap());
    let mut next = || parts.next().unwrap();
    let (high, low) = (next() << 16 | next(), next() << 16);
    let fixed: Vec<u8> =
        [0xFEEF04BD, 0x10000, high, low, high, low, 0x3F, 0, 0x40004, 1, 0, 0, 0u32]
            .iter()
            .flat_map(|number| number.to_le_bytes())
            .collect();
    let strings: Vec<u8> = [
        ("FileDescription", "Inlet"),
        ("FileVersion", &text),
        ("InternalName", "Inlet"),
        ("OriginalFilename", "inlet.exe"),
        ("ProductName", "Inlet"),
        ("ProductVersion", &text),
    ]
    .iter()
    .flat_map(|(name, value)| {
        let value = wide(value);
        padded(block(name, value.len() as u16 / 2, 1, &value))
    })
    .collect();
    let table = block(&format!("{ENGLISH:04x}{UNICODE:04x}"), 0, 1, &strings);
    let translation = [ENGLISH.to_le_bytes(), UNICODE.to_le_bytes()].concat();
    let mut value = padded(fixed);
    value.extend(padded(block("StringFileInfo", 0, 1, &table)));
    value.extend(block("VarFileInfo", 0, 1, &block("Translation", 4, 0, &translation)));
    block("VS_VERSION_INFO", 52, 0, &value)
}

fn block(name: &str, value_length: u16, text: u16, inside: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0, 0];
    bytes.extend(value_length.to_le_bytes());
    bytes.extend(text.to_le_bytes());
    bytes.extend(wide(name));
    pad(&mut bytes);
    bytes.extend(inside);
    let length = bytes.len() as u16;
    bytes[..2].copy_from_slice(&length.to_le_bytes());
    bytes
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

fn padded(mut bytes: Vec<u8>) -> Vec<u8> {
    pad(&mut bytes);
    bytes
}

fn pad(bytes: &mut Vec<u8>) {
    bytes.resize(bytes.len().next_multiple_of(4), 0);
}
