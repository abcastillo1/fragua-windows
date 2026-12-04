//! Windows: no Accessibility API wired up yet; the Passwords plugin can't see or fill fields
//! in other apps. Same API as `ax.rs` so the rest of the plugin compiles.
#![allow(dead_code)]

use std::time::Duration;

pub fn trusted() -> bool {
    false
}

pub fn open_settings() {}

#[derive(Clone, PartialEq)]
pub struct El(());

impl El {
    pub fn string(&self, _name: &str) -> Option<String> {
        None
    }
    pub fn role(&self) -> String {
        String::new()
    }
    pub fn subrole(&self) -> String {
        String::new()
    }
    pub fn frame(&self) -> Option<(f64, f64, f64, f64)> {
        None
    }
    pub fn focus(&self) -> bool {
        false
    }
    pub fn is_text_field(&self) -> bool {
        false
    }
    pub fn is_secure(&self) -> bool {
        false
    }
}

#[derive(Clone)]
pub struct Field {
    pub el: El,
    pub username: Option<El>,
    pub password: Option<El>,
    pub frame: (f64, f64, f64, f64),
    pub pid: i32,
    pub bundle: String,
    pub app_name: String,
    pub host: Option<String>,
}

pub struct Focus {
    pub el: El,
    pub pid: i32,
    pub bundle: String,
    pub app_name: String,
}

pub fn frontmost() -> Option<(i32, String, String)> {
    None
}

pub fn activate(_pid: i32) {}

pub fn is_browser(_bundle: &str) -> bool {
    false
}

pub fn browser_app_name(_bundle: &str) -> Option<&'static str> {
    None
}

pub fn js_browser(_bundle: &str) -> Option<&'static str> {
    None
}

pub fn focused() -> Option<Focus> {
    None
}

pub fn focused_field() -> Option<Field> {
    None
}

pub fn classify(_f: Focus) -> Option<Field> {
    None
}

pub fn type_text(_text: &str) {}

pub fn fill(_field: &Field, _username: &str, _password: &str) {}

pub fn copy_concealed(_text: &str, _clear_after: Duration) {}
