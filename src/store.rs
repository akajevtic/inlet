use std::io::ErrorKind;
use std::path::Path;
use std::{fs, io};

use crate::vault;

pub fn load<T>(name: &str, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    load_from(&vault::place(name).ok()?, parse)
}

pub fn save(name: &str, text: &str) -> io::Result<()> {
    replace(&vault::place(name)?, text)
}

fn load_from<T>(path: &Path, parse: impl Fn(&str) -> Option<T>) -> Option<T> {
    let text = match fs::read(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return None,
        read => read.ok().and_then(|bytes| String::from_utf8(bytes).ok()),
    };
    let parsed = text.and_then(|text| parse(&text));
    if parsed.is_none() {
        let _ = fs::copy(path, path.with_extension("damaged.txt"));
    }
    parsed
}

pub fn replace(path: &Path, text: &str) -> io::Result<()> {
    let fresh = path.with_extension("new");
    fs::write(&fresh, text)?;
    fs::rename(fresh, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn damaged_file_is_kept_as_a_copy() {
        let folder = std::env::temp_dir().join(format!("inlet-store-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join("list.txt");
        let parse = |text: &str| text.parse::<u32>().ok();
        assert_eq!(load_from(&path, parse), None);
        assert!(!folder.join("list.damaged.txt").exists());
        replace(&path, "7").unwrap();
        replace(&path, "8").unwrap();
        assert_eq!(load_from(&path, parse), Some(8));
        fs::write(&path, [0xFF, 0xFE]).unwrap();
        assert_eq!(load_from(&path, parse), None);
        assert_eq!(fs::read(folder.join("list.damaged.txt")).unwrap(), [0xFF, 0xFE]);
        fs::remove_dir_all(folder).unwrap();
    }
}
