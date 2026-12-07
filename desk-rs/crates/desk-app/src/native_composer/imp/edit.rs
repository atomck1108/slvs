//! Отмена и повтор правок поля.

use super::*;

/// Буква клавиши в первой (латинской) раскладке: Ctrl+W и Ctrl+Z работают и в русской.
pub(super) fn latin(view: &gtk::TextView, ev: &gdk::EventKey) -> gdk::keys::Key {
    gdk::Keymap::for_display(&view.display())
        .and_then(|km| km.translate_keyboard_state(ev.hardware_keycode() as u32, gdk::ModifierType::empty(), 0))
        .map(|(k, ..)| gdk::keys::Key::from(k))
        .unwrap_or_else(|| ev.keyval())
        .to_lower()
}

pub(super) fn snapshot(view: &gtk::TextView) -> (String, i32) {
    let b = view.buffer();
    (text_of(view), b.map(|b| b.cursor_position()).unwrap_or(0))
}

pub(super) fn restore(f: &Field, to: (String, i32)) {
    f.st.borrow_mut().restoring = true;
    if let Some(b) = f.view.buffer() {
        b.set_text(&to.0);
        b.place_cursor(&b.iter_at_offset(to.1));
    }
    let mut st = f.st.borrow_mut();
    st.restoring = false;
    st.last_edit = None;
}

/// Шаг отмены: до правки, если с прошлой прошло больше 0,8 с или сменился вид (ввод ↔ удаление).
pub(super) fn note_edit(view: &gtk::TextView, st: &Rc<RefCell<FieldState>>, insert: bool) {
    let mut s = st.borrow_mut();
    if s.restoring {
        return;
    }
    let fresh = s.last_edit.is_none_or(|(t, kind)| kind != insert || t.elapsed() > Duration::from_millis(800));
    s.last_edit = Some((Instant::now(), insert));
    if fresh {
        drop(s);
        let snap = snapshot(view);
        let mut s = st.borrow_mut();
        s.undo.push(snap);
        if s.undo.len() > 200 {
            s.undo.remove(0);
        }
        s.redo.clear();
    }
}
