//! The field's edits: iced_widget 0.14.2's `text_input::editor`
//! (crate-private there), but for where the caret is drawn after them
//! ([`Cursor::follow`]).

use iced::advanced::graphics::text::cosmic_text::Drawn;
use iced::advanced::graphics::text::letters;
use iced::widget::text_input::Value;

use super::cursor::Cursor;

pub struct Editor<'a> {
    value: &'a mut Value,
    cursor: &'a mut Cursor,
}

impl<'a> Editor<'a> {
    pub fn new(value: &'a mut Value, cursor: &'a mut Cursor) -> Editor<'a> {
        Editor { value, cursor }
    }

    pub fn contents(&self) -> String {
        self.value.to_string()
    }

    pub fn insert(&mut self, character: char) {
        if let Some((left, right)) = self.cursor.selection(self.value) {
            self.cursor.move_left(self.value);
            self.value.remove_many(left, right);
        }

        self.value.insert(self.cursor.end(self.value), character);
        self.cursor.move_right(self.value);
        self.cursor.follow(self.value);
    }

    pub fn paste(&mut self, content: Value) {
        let length = content.len();
        if length == 0 && self.cursor.selection(self.value).is_none() {
            return;
        }
        if let Some((left, right)) = self.cursor.selection(self.value) {
            self.cursor.move_left(self.value);
            self.value.remove_many(left, right);
        }

        self.value.insert_many(self.cursor.end(self.value), content);

        self.cursor.move_right_by_amount(self.value, length);
        self.cursor.follow(self.value);
    }

    pub fn backspace(&mut self) {
        match self.cursor.selection(self.value) {
            Some((start, end)) => {
                self.cursor.move_left(self.value);
                self.value.remove_many(start, end);
                self.cursor.follow(self.value);
            }
            None => {
                let start = self.cursor.start(self.value);

                if start > 0 {
                    self.cursor.move_left(self.value);
                    self.value.remove(start - 1);
                    self.cursor.follow(self.value);
                }
            }
        }
    }

    /// Deletes what is marked, or else the letter after the caret, which
    /// stays drawn where it is, at `beside`.
    pub fn delete(&mut self, beside: Drawn) {
        match self.cursor.selection(self.value) {
            Some(_) => {
                self.backspace();
            }
            None => {
                let end = self.cursor.end(self.value);

                if end < self.value.len() {
                    self.value.remove(end);
                    let beside = letters::drawn_in(&self.value.to_string(), beside);
                    self.cursor.put(end, beside);
                }
            }
        }
    }
}
