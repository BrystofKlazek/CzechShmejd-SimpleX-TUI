//! Single-line text editor with a cursor, and the interactive file picker.
use crate::model::{human_size, one_line};
use std::{
    fs,
    path::{Path, PathBuf},
};
use unicode_width::UnicodeWidthChar;

const MAX_INPUT: usize = 32 * 1024;

/// Minimal line editor. `cursor` is a byte offset that always sits on a char boundary.
#[derive(Default)]
pub struct LineEditor {
    text: String,
    cursor: usize,
}

impl LineEditor {
    pub fn as_str(&self) -> &str {
        &self.text
    }
    pub fn set(&mut self, s: String) {
        self.text = s;
        self.cursor = self.text.len();
    }
    pub fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }
    pub fn clear(&mut self) {
        self.take();
    }
    pub fn insert_str(&mut self, s: &str) {
        let room = MAX_INPUT.saturating_sub(self.text.len());
        let s: String = s
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .scan(0, |n, c| {
                *n += c.len_utf8();
                (*n <= room).then_some(c)
            })
            .collect();
        self.text.insert_str(self.cursor, &s);
        self.cursor += s.len();
    }
    pub fn insert(&mut self, c: char) {
        self.insert_str(c.encode_utf8(&mut [0; 4]));
    }
    fn prev(&self) -> usize {
        self.text[..self.cursor]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }
    fn next(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map_or(self.cursor, |c| self.cursor + c.len_utf8())
    }
    pub fn backspace(&mut self) {
        let p = self.prev();
        self.text.replace_range(p..self.cursor, "");
        self.cursor = p;
    }
    pub fn delete(&mut self) {
        let n = self.next();
        self.text.replace_range(self.cursor..n, "");
    }
    pub fn left(&mut self) {
        self.cursor = self.prev();
    }
    pub fn right(&mut self) {
        self.cursor = self.next();
    }
    pub fn home(&mut self) {
        self.cursor = 0;
    }
    pub fn end(&mut self) {
        self.cursor = self.text.len();
    }
    /// Ctrl+W: delete the word before the cursor (and the spaces after it).
    pub fn delete_word(&mut self) {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end();
        let start = trimmed
            .rfind(char::is_whitespace)
            .map_or(0, |i| i + trimmed[i..].chars().next().unwrap().len_utf8());
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    /// The part of the text visible in `width` columns, and the cursor column in it.
    pub fn view(&self, width: usize) -> (String, u16) {
        let width = width.max(1);
        let w = |c: char| c.width().unwrap_or(0);
        // Start far enough left that the cursor stays visible.
        let mut start = self.cursor;
        let mut used = 0;
        for (i, c) in self.text[..self.cursor].char_indices().rev() {
            if used + w(c) >= width {
                break;
            }
            used += w(c);
            start = i;
        }
        let mut shown = String::new();
        let mut total = 0;
        for c in self.text[start..].chars() {
            if total + w(c) > width {
                break;
            }
            total += w(c);
            shown.push(c);
        }
        (shown, used as u16)
    }
}

pub struct Entry {
    pub path: PathBuf,
    pub label: String,
    pub is_dir: bool,
}

pub struct Picker {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub selected: usize,
    pub show_hidden: bool,
    pub error: Option<String>,
}

impl Picker {
    pub fn new(dir: PathBuf) -> Self {
        let mut p = Self {
            dir,
            entries: vec![],
            selected: 0,
            show_hidden: false,
            error: None,
        };
        p.refresh();
        p
    }

    pub fn refresh(&mut self) {
        self.error = None;
        self.entries.clear();
        match fs::read_dir(&self.dir) {
            Ok(rd) => {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') && !self.show_hidden {
                        continue;
                    }
                    let path = e.path();
                    let Ok(meta) = fs::metadata(&path) else {
                        continue; // broken symlink etc.
                    };
                    let is_dir = meta.is_dir();
                    if !is_dir && !meta.is_file() {
                        continue; // sockets, devices, fifos
                    }
                    let label = if is_dir {
                        format!("{}/", one_line(&name))
                    } else {
                        format!("{}  ({})", one_line(&name), human_size(meta.len()))
                    };
                    self.entries.push(Entry {
                        path,
                        label,
                        is_dir,
                    });
                }
            }
            Err(e) => self.error = Some(format!("cannot read directory: {e}")),
        }
        self.entries
            .sort_by_key(|e| (!e.is_dir, e.label.to_lowercase()));
        self.selected = 0;
    }

    pub fn move_by(&mut self, delta: isize) {
        let max = self.entries.len().saturating_sub(1) as isize;
        self.selected = (self.selected as isize + delta).clamp(0, max) as usize;
    }

    /// Go to the parent directory and keep the directory we came from selected.
    pub fn up(&mut self) {
        let Some(parent) = self.dir.parent().map(Path::to_owned) else {
            return;
        };
        let came_from = std::mem::replace(&mut self.dir, parent);
        self.refresh();
        if let Some(i) = self.entries.iter().position(|e| e.path == came_from) {
            self.selected = i;
        }
    }

    pub fn enter(&mut self, dir: PathBuf) {
        self.dir = dir;
        self.refresh();
    }

    pub fn toggle_hidden(&mut self) {
        self.show_hidden = !self.show_hidden;
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_unicode_text() {
        let mut e = LineEditor::default();
        e.insert_str("žluťoučký kůň");
        e.left();
        e.left();
        e.backspace(); // removes 'k'
        assert_eq!(e.as_str(), "žluťoučký ůň");
        e.home();
        e.delete();
        assert_eq!(e.as_str(), "luťoučký ůň");
        e.end();
        e.delete_word();
        assert_eq!(e.as_str(), "luťoučký ");
        e.delete_word();
        assert_eq!(e.as_str(), "");
        e.insert_str("a\nb");
        assert_eq!(e.take(), "a b");
    }

    #[test]
    fn view_keeps_cursor_visible() {
        let mut e = LineEditor::default();
        e.insert_str("0123456789");
        let (s, x) = e.view(5);
        assert_eq!((s.as_str(), x), ("6789", 4));
        e.home();
        let (s, x) = e.view(5);
        assert_eq!((s.as_str(), x), ("01234", 0));
    }

    #[test]
    fn picker_lists_dirs_first_and_hides_dotfiles() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("b.txt"), b"xy").unwrap();
        fs::write(d.path().join(".hidden"), b"").unwrap();
        fs::create_dir(d.path().join("z dir")).unwrap();
        let mut p = Picker::new(d.path().to_owned());
        let labels: Vec<_> = p.entries.iter().map(|e| e.label.as_str()).collect();
        assert_eq!(labels, ["z dir/", "b.txt  (2 B)"]);
        p.toggle_hidden();
        assert_eq!(p.entries.len(), 3);
        p.enter(d.path().join("z dir"));
        p.up();
        assert_eq!(p.entries[p.selected].label, "z dir/");
    }
}
