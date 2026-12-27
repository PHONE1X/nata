use gtk::{glib, prelude::*};
use std::sync::mpsc;
use std::time::Duration;
pub fn page(title: &str, subtitle: &str) -> gtk::Box {
    let b = gtk::Box::new(gtk::Orientation::Vertical, 16);
    b.set_margin_start(20);
    b.set_margin_end(20);
    b.set_margin_top(20);
    b.set_margin_bottom(28);
    let l = gtk::Label::builder()
        .label(title)
        .xalign(0.)
        .wrap(true)
        .build();
    l.add_css_class("title-1");
    b.append(&l);
    note(&b, subtitle);
    b
}
pub fn group(parent: &gtk::Box, title: &str) -> gtk::Box {
    let shell = gtk::Box::new(gtk::Orientation::Vertical, 0);
    shell.add_css_class("card");
    let g = gtk::Box::new(gtk::Orientation::Vertical, 9);
    g.set_margin_start(15);
    g.set_margin_end(15);
    g.set_margin_top(14);
    g.set_margin_bottom(14);
    let l = gtk::Label::builder()
        .label(title)
        .xalign(0.)
        .wrap(true)
        .build();
    l.add_css_class("heading");
    g.append(&l);
    shell.append(&g);
    parent.append(&shell);
    g
}
pub fn note(p: &gtk::Box, text: &str) -> gtk::Label {
    let l = gtk::Label::builder()
        .label(text)
        .xalign(0.)
        .wrap(true)
        .build();
    l.set_max_width_chars(72);
    p.append(&l);
    l
}
pub fn entry(p: &gtk::Box, title: &str, value: &str) -> gtk::Entry {
    let l = note(p, title);
    let e = gtk::Entry::new();
    e.set_hexpand(true);
    e.set_text(value);
    l.set_mnemonic_widget(Some(&e));
    p.append(&e);
    e
}
pub fn action(p: &gtk::Box, title: &str) -> gtk::Button {
    let b = gtk::Button::with_label(title);
    b.set_halign(gtk::Align::Start);
    p.append(&b);
    b
}
pub fn output(p: &gtk::Box) -> gtk::Label {
    let l = note(p, "");
    l.set_selectable(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.add_css_class("caption");
    l
}
pub fn job(
    button: &gtk::Button,
    label: &gtk::Label,
    work: impl FnOnce() -> Result<String, String> + Send + 'static,
) {
    task(button, label, work, |out, label| label.set_text(&out))
}
pub fn task<T: Send + 'static>(
    button: &gtk::Button,
    label: &gtk::Label,
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    done: impl Fn(T, &gtk::Label) + 'static,
) {
    button.set_sensitive(false);
    label.set_text("Выполняется…");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    let btn = button.downgrade();
    let dest = label.downgrade();
    glib::timeout_add_local(Duration::from_millis(80), move || {
        let (Some(b), Some(l)) = (btn.upgrade(), dest.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        match rx.try_recv() {
            Ok(result) => {
                b.set_sensitive(true);
                match result {
                    Ok(x) => done(x, &l),
                    Err(e) => l.set_text(&format!("Не выполнено: {e}")),
                };
                glib::ControlFlow::Break
            }
            Err(mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
            Err(mpsc::TryRecvError::Disconnected) => {
                b.set_sensitive(true);
                l.set_text("Фоновая задача прервана.");
                glib::ControlFlow::Break
            }
        }
    });
}
pub fn setup_button(p: &gtk::Box, out: &gtk::Label, title: &str, args: &[&str]) {
    let a: Vec<String> = args.iter().map(|x| x.to_string()).collect();
    let out = out.clone();
    action(p, title).connect_clicked(move |b| {
        let a = a.clone();
        job(b, &out, move || {
            crate::runtime::setup(&a.iter().map(String::as_str).collect::<Vec<_>>())
        })
    });
}
pub fn save(v: Vec<(String, String)>) -> Result<String, String> {
    if v.is_empty() {
        return Ok("Нет изменений.".into());
    }
    crate::config::save(&v)?;
    let shadowed: Vec<&str> = v
        .iter()
        .filter(|(k, _)| std::env::var_os(format!("DICTATE_{k}")).is_some_and(|s| !s.is_empty()))
        .map(|(k, _)| k.as_str())
        .collect();
    if shadowed.is_empty() {
        Ok("Настройки сохранены для следующего запуска диктовки.".into())
    } else {
        Ok(format!(
            "Файл сохранён. Переменные окружения DICTATE_* имеют приоритет для: {}.",
            shadowed.join(", ")
        ))
    }
}
