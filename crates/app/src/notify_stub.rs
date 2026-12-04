//! Windows: system notifications aren't wired up yet; they are dropped.

#[derive(Clone, Copy)]
#[allow(dead_code)]
pub enum Source {
    WhatsApp,
    Claude,
    Plain,
}

pub fn init() {}

pub fn notify(_source: Source, _title: &str, _subtitle: &str, _body: &str) {}
