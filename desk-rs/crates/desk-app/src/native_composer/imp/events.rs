//! Сигналы GTK поля и клавиши.

use super::*;

/// Поставить поле на место после раскладки (раз за проход главного цикла, сколько бы сигналов ни пришло).
fn queue_place(f: &Field) {
    if std::mem::replace(&mut f.st.borrow_mut().place_queued, true) {
        return;
    }
    let f2 = f.clone();
    glib::idle_add_local_once(move || {
        f2.st.borrow_mut().place_queued = false;
        place(&f2);
    });
}

pub(super) fn connect(f: &Field) {
    let view = &f.view;
    let Some(buffer) = view.buffer() else { return };
    {
        let (st, v) = (f.st.clone(), view.clone());
        buffer.connect_insert_text(move |_, _, _| note_edit(&v, &st, true));
    }
    {
        let (st, v) = (f.st.clone(), view.clone());
        buffer.connect_delete_range(move |_, _, _| note_edit(&v, &st, false));
    }
    {
        let field = f.clone();
        buffer.connect_changed(move |b| {
            let empty = b.text(&b.start_iter(), &b.end_iter(), false).is_none_or(|t| t.trim().is_empty());
            let id = {
                let mut st = field.st.borrow_mut();
                st.trace_pending = true;
                let flipped = st.empty != empty;
                st.empty = empty;
                flipped.then(|| st.id.clone())
            };
            if let Some(id) = id {
                emit(&id, "empty", json!({ "v": empty }));
            }
            paint_now(&field);
            // Высота по тексту — когда GTK разложит строки (после кадра).
            queue_place(&field);
        });
    }
    {
        let st = f.st.clone();
        view.connect_preedit_changed(move |_, s| st.borrow_mut().preedit = !s.is_empty());
    }
    {
        let field = f.clone();
        view.connect_size_allocate(move |_, _| queue_place(&field));
    }
    {
        // GTK раскладывает длинный текст по частям, в простое: высота строк уточняется уже после
        // `changed` буфера и без смены размера окна поля. Единственный след — `upper` адъюстмента:
        // без этого поле оставалось ниже текста, пока не нажмут что-нибудь ещё.
        if let Some(adj) = view.vadjustment() {
            let field = f.clone();
            adj.connect_changed(move |_| queue_place(&field));
        }
    }
    {
        let st = f.st.clone();
        view.connect_realize(move |v| {
            let Some(clock) = v.frame_clock() else { return };
            let (st, v) = (st.clone(), v.clone());
            clock.connect_after_paint(move |_| trace_painted(&v, &st));
        });
    }
    for focus in [true, false] {
        let st = f.st.clone();
        let handler = move |_: &gtk::TextView, _: &gdk::EventFocus| {
            emit_for(&st, "focus", json!({ "v": focus }));
            glib::Propagation::Proceed
        };
        if focus {
            view.connect_focus_in_event(handler);
        } else {
            view.connect_focus_out_event(handler);
        }
    }
    {
        let st = f.st.clone();
        view.connect_button_press_event(move |_, _| {
            emit_for(&st, "press", json!({}));
            glib::Propagation::Proceed
        });
    }
    {
        let st = f.st.clone();
        view.connect_paste_clipboard(move |v| {
            v.stop_signal_emission_by_name("paste-clipboard");
            let clip = gtk::Clipboard::get(&gdk::SELECTION_CLIPBOARD);
            let targets: Vec<String> = clip.wait_for_targets().unwrap_or_default().iter().map(|a| a.name().to_string()).collect();
            if paste_is_files(&targets) {
                emit_for(&st, "paste", json!({}));
            } else if let Some(b) = v.buffer() {
                b.paste_clipboard(&clip, None, true);
            }
        });
    }
    view.drag_dest_add_uri_targets();
    {
        let st = f.st.clone();
        view.connect_drag_data_received(move |v, ctx, _, _, data, _, time| {
            let uris: Vec<String> = data.uris().iter().map(|u| u.to_string()).collect();
            let files = file_uris(&uris, data.text().as_deref());
            if files.is_empty() {
                return;
            }
            v.stop_signal_emission_by_name("drag-data-received");
            ctx.drag_finish(true, false, time);
            emit_for(&st, "drop", json!({ "uris": files.join("\n") }));
        });
    }
    {
        let field = f.clone();
        view.connect_key_press_event(move |v, ev| on_key(&field, v, ev));
    }
}

fn on_key(f: &Field, v: &gtk::TextView, ev: &gdk::EventKey) -> glib::Propagation {
    let stop = glib::Propagation::Stop;
    let mods = ev.state();
    let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = mods.contains(gdk::ModifierType::SHIFT_MASK);
    let alt = mods.contains(gdk::ModifierType::MOD1_MASK);
    let k = ev.keyval();
    let (wv, app) = match HOST.with(|h| h.borrow().as_ref().map(|h| (h.wv.clone(), h.app.clone()))) {
        Some(x) => x,
        None => return glib::Propagation::Proceed,
    };
    if crate::global_key(&wv, ev, &app) {
        return stop;
    }
    let (id, typing) = {
        let mut st = f.st.borrow_mut();
        let typing = st.typing.hit(Instant::now());
        (st.id.clone(), typing)
    };
    if typing {
        // Не на пути нажатия: сначала GTK обработает клавишу и нарисует символ, потом — вызов JS.
        let id = id.clone();
        glib::idle_add_local_once(move || emit(&id, "typing", json!({})));
    }
    if k == key::Return || k == key::KP_Enter || k == key::ISO_Enter {
        let preedit = f.st.borrow().preedit;
        if !enter_submits(shift, alt, preedit) {
            return glib::Propagation::Proceed;
        }
        let text = text_of(v);
        let (disabled, can_empty) = {
            let st = f.st.borrow();
            (st.disabled, st.can_send_empty)
        };
        if disabled || (text.trim().is_empty() && !can_empty) {
            return stop;
        }
        set_text(f, "");
        emit(&id, "submit", json!({ "text": text }));
        return stop;
    }
    if k == key::Escape {
        emit(&id, "key", json!({ "key": "Escape" }));
        return stop;
    }
    // Стрелка вверх в пустом поле — правка последнего сообщения (решает страница); в непустом —
    // обычное движение курсора.
    if (k == key::Up || k == key::KP_Up) && !ctrl && !shift && !alt {
        let (empty, preedit) = {
            let st = f.st.borrow();
            (st.empty, st.preedit)
        };
        if empty && !preedit && text_of(v).is_empty() {
            emit(&id, "key", json!({ "key": "ArrowUp" }));
            return stop;
        }
    }
    if ctrl && !alt {
        let l = latin(v, ev);
        if l == key::w {
            let Some(b) = v.buffer() else { return stop };
            let (s, e) = b.selection_bounds().map(|(s, e)| (s.offset(), e.offset())).unwrap_or_else(|| {
                let c = b.cursor_position();
                (c, c)
            });
            emit(&id, "expand", json!({ "text": text_of(v), "start": s, "end": e, "shrink": shift }));
            return stop;
        }
        let redo = (l == key::z && shift) || l == key::y;
        if l == key::z || redo {
            let step = {
                let mut st = f.st.borrow_mut();
                if redo { st.redo.pop() } else { st.undo.pop() }
            };
            if let Some(to) = step {
                let now = snapshot(v);
                {
                    let mut st = f.st.borrow_mut();
                    if redo { st.undo.push(now) } else { st.redo.push(now) }
                }
                restore(f, to);
            }
            return stop;
        }
    }
    glib::Propagation::Proceed
}
