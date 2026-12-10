//! Поле: создание, закрытие, стиль и положение поверх страницы.

use super::*;

pub(super) fn close(id: &str) {
    let field = HOST.with(|h| h.borrow_mut().as_mut().and_then(|h| h.fields.remove(id)));
    if let Some(f) = field {
        let overlay = HOST.with(|h| h.borrow().as_ref().map(|h| h.overlay.clone()));
        let had_focus = f.view.has_focus();
        if let Some(o) = overlay {
            o.remove(&f.scroll);
        }
        if had_focus {
            focus_page();
        }
    }
}

pub(super) fn open(id: &str, rect: Rect, style: Style, text: &str) {
    let Some((overlay, serial)) = HOST.with(|h| {
        h.borrow_mut().as_mut().map(|h| {
            h.serial += 1;
            (h.overlay.clone(), h.serial)
        })
    }) else {
        return;
    };
    let view = gtk::TextView::new();
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.set_accepts_tab(false);
    let scroll = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    scroll.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroll.set_shadow_type(gtk::ShadowType::None);
    scroll.set_halign(gtk::Align::Start);
    scroll.set_valign(gtk::Align::Start);
    scroll.add(&view);
    let class = format!("slvs-composer-{serial}");
    scroll.style_context().add_class(&class);
    view.style_context().add_class(&class);
    let st = Rc::new(RefCell::new(FieldState { id: id.to_string(), class, rect, visible: true, empty: true, ..Default::default() }));
    let field = Field { scroll: scroll.clone(), view: view.clone(), st: st.clone() };
    connect(&field);
    apply_style(&field, style);
    overlay.add_overlay(&scroll);
    view.show();
    if !text.is_empty() {
        set_text(&field, text);
    }
    place(&field);
    HOST.with(|h| {
        if let Some(h) = h.borrow_mut().as_mut() {
            h.fields.insert(id.to_string(), field);
        }
    });
}

pub(super) fn apply_style(f: &Field, s: Style) {
    let z = zoom();
    let provider = gtk::CssProvider::new();
    let class = f.st.borrow().class.clone();
    if let Err(e) = provider.load_from_data(field_css(&class, &s, z).as_bytes()) {
        tracing::warn!("нативное поле ввода: CSS не принят: {e}");
    }
    {
        let mut st = f.st.borrow_mut();
        for ctx in [f.view.style_context(), f.scroll.style_context()] {
            if let Some(old) = &st.provider {
                ctx.remove_provider(old);
            }
            ctx.add_provider(&provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        st.provider = Some(provider);
    }
    let [t, r, b, l] = s.padding.map(|p| (p * z).round() as i32);
    f.view.set_left_margin(l.max(0));
    f.view.set_right_margin(r.max(0));
    f.view.set_top_margin(t.max(0));
    f.view.set_bottom_margin(b.max(0));
    // Высота строки как у страницы: GTK задаёт не line-height, а промежутки между строками.
    let natural = f.view.create_pango_layout(Some("Ag")).pixel_size().1 as f64;
    let extra = ((s.line_height * z) - natural).max(0.0).round() as i32;
    f.view.set_pixels_above_lines(extra / 2);
    f.view.set_pixels_below_lines(extra - extra / 2);
    f.view.set_pixels_inside_wrap(extra);
    f.st.borrow_mut().style = s;
}

/// Высота текста с отступами, пиксели окна.
fn content_height(view: &gtk::TextView) -> f64 {
    let Some(b) = view.buffer() else { return 0.0 };
    let (y, h) = view.line_yrange(&b.end_iter());
    (y + h + view.top_margin() + view.bottom_margin()) as f64
}

/// Поставить поле на место: низ — у низа места страницы, высота — по тексту.
pub(super) fn place(f: &Field) {
    let z = zoom();
    let (rect, visible, min, max, old) = {
        let st = f.st.borrow();
        (st.rect, st.visible, st.style.min_height, st.style.max_height, st.height)
    };
    if !visible || rect.w < 2.0 || rect.h < 2.0 {
        // Спрятанное поле в фокусе оставило бы окно без фокуса: клавиши не дошли бы ни до диалога
        // страницы поверх, ни до самой страницы.
        let had_focus = f.view.has_focus();
        f.scroll.hide();
        if had_focus {
            focus_page();
        }
        return;
    }
    let min_px = (min.max(1.0) * z).round();
    // Строка GTK на пару пикселей выше строки страницы — не повод расти.
    let content = content_height(&f.view);
    let content = if content < min_px + 4.0 { min_px } else { content };
    let h = fit_height(content, min_px, if max > 0.0 { max * z } else { 0.0 }).max(1.0);
    let bottom = (rect.y + rect.h) * z;
    let x = (rect.x * z).round().max(0.0) as i32;
    let y = (bottom - h).round().max(0.0) as i32;
    let w = (rect.w * z).round() as i32;
    if f.scroll.margin_start() != x {
        f.scroll.set_margin_start(x);
    }
    if f.scroll.margin_top() != y {
        f.scroll.set_margin_top(y);
    }
    if f.scroll.size_request() != (w, h as i32) {
        f.scroll.set_size_request(w, h as i32);
    }
    f.scroll.show();
    // Пока поле росло, а его окно ещё не вырастало, GTK прокручивал текст за кареткой вверх; когда всё
    // уместилось, этот сдвиг остаётся (верх обрезан, снизу пусто): без прокрутки — нулевой.
    if content <= h {
        if let Some(adj) = f.view.vadjustment().filter(|a| a.value() != 0.0) {
            adj.set_value(0.0);
        }
    }
    if h as i32 != old {
        let id = {
            let mut st = f.st.borrow_mut();
            st.height = h as i32;
            st.id.clone()
        };
        emit(&id, "height", json!({ "v": h / z }));
    }
}
