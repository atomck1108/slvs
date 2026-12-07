//! Отрисовка изменённого текста сразу и замер `SLVS_INPUT_TRACE`.

use super::*;

/// Кадр с изменённым текстом отрисован: строка в SLVS_INPUT_TRACE (только для замера).
pub(super) fn trace_painted(v: &gtk::TextView, st: &Rc<RefCell<FieldState>>) {
    if !std::mem::take(&mut st.borrow_mut().trace_pending) {
        return;
    }
    let len = v.buffer().map(|b| b.char_count()).unwrap_or(0);
    TRACE.with(|t| {
        if let Some(file) = t.borrow_mut().as_mut() {
            let _ = writeln!(file, "{:.3} {len}", now_ms());
        }
    });
}

/// Нарисовать изменённый текст сразу, не дожидаясь тика часов кадров GTK. Без этого символ ждал
/// следующего кадра окна — до 16,7 мс, если окно только что перерисовывалось (стрим, анимации
/// страницы). Сразу после проверки раскладки текста GTK (её idle — приоритет 125), до прочего.
/// На Wayland окно до ответа композитора «заморожено» — тогда это ничего не делает, рисует кадр.
pub(super) fn paint_now(f: &Field) {
    if f.st.borrow().paint_queued {
        return;
    }
    f.st.borrow_mut().paint_queued = true;
    let (view, st) = (f.view.clone(), f.st.clone());
    // SAFETY: 126 — обычный приоритет GLib (между GDK_PRIORITY_REDRAW + 5 и G_PRIORITY_DEFAULT_IDLE).
    let prio: glib::Priority = unsafe { glib::translate::from_glib(126) };
    glib::idle_add_local_full(prio, move || {
        st.borrow_mut().paint_queued = false;
        if let Some(win) = view.toplevel().and_then(|t| t.window()) {
            use glib::translate::ToGlibPtr;
            // SAFETY: живое окно GDK в главном потоке; функция устарела в 3.22, но рисует как и раньше.
            unsafe { gdk::ffi::gdk_window_process_updates(win.to_glib_none().0, glib::ffi::GTRUE) };
            trace_painted(&view, &st);
        }
        glib::ControlFlow::Break
    });
}

fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}
