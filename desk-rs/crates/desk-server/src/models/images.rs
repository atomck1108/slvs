use std::collections::HashMap;

use super::curate::{ids_on_route, route_tail, Selection};

/// Сколько моделей изображений маршрута держать (отдельно от [`ROUTE_LIMIT`] моделей чата).
pub const IMAGE_LIMIT: usize = 30;

/// Отбор моделей изображений маршрута (какие это модели — решает каталог, например `features` Bothub):
/// закреплённые `strong` остаются всегда, остальные — без меток (`:free`, `:<хэш>`), хвостов
/// (`/latest`) и `<маршрут>/default`, новые (по `created`) первыми, не больше `limit` вместе с
/// закреплёнными. Маленькие и `preview` здесь не отсекаются: у картинок `mini`/`flash` — обычные модели.
pub fn select_images(ids: &[String], created: &HashMap<String, i64>, route: &str, strong: &[String], limit: usize) -> Selection {
    let on_route = ids_on_route(ids, route);
    let mut out = Selection { kept: on_route.iter().filter(|id| strong.contains(id)).map(|id| (*id).clone()).collect(), ..Selection::default() };
    let mut rest: Vec<&String> = on_route
        .into_iter()
        .filter(|id| !strong.contains(id))
        .filter(|id| {
            let t = route_tail(id);
            t != "default" && !t.contains(':') && !t.contains('/')
        })
        .collect();
    rest.sort_by(|a, b| created.get(b.as_str()).cmp(&created.get(a.as_str())).then_with(|| a.cmp(b)));
    for id in rest {
        out.push_limited(id, limit);
    }
    out
}
