//! Decorative surfaces following Rune's Windows caption geometry. Rune still
//! owns the glyphs, hover, press, accessibility, Snap Layouts and resize edges.
use super::*;

pub(super) fn decorate(header: El, chrome: rune::ChromeInsets) -> El {
    let left = chrome.leading > 0.;
    let width = chrome.leading + chrome.trailing;
    let height = chrome.height;
    if width <= 0. || height <= 0. {
        return header;
    }
    let slot = width / 3.;
    let edge = Some(0.);
    let mut group = row()
        .key("caption-surfaces")
        .dir(rune::Direction::Ltr)
        .pin(
            if left { edge } else { None },
            edge,
            if left { None } else { edge },
            None,
        )
        .size(width, height)
        .a11y_hidden();
    for i in 0..3 {
        let close = i == if left { 0 } else { 2 };
        let (top, bottom, stroke) = if close {
            (
                oklch(0.35, 0.09, 24.),
                oklch(0.27, 0.07, 24.),
                oklcha(0.75, 0.17, 24., 0.40),
            )
        } else {
            (raised(), card_top(), rim())
        };
        let surface = el()
            .key(format!("caption-surface-{i}"))
            .size((slot * 0.77).min(36.), (height * 0.8).min(30.))
            .radius(8.)
            .gradient(top, bottom)
            .border(1., stroke);
        group = group.child(el().size(slot, height).center().child(surface));
    }
    header.child(group)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_surfaces_center_on_windows_targets_at_both_widths() {
        fn scene(c: &rune::ChromeInsets, cx: &mut Cx<rune::ChromeInsets>) -> El {
            let header = el().w_full().h(58.).pl(c.leading).pr(c.trailing);
            col().w(cx.window_size().0).child(decorate(header, *c))
        }
        for (width, leading, trailing, height) in [
            (1024., 0., 138., 58.),
            (480., 0., 138., 32.),
            (480., 138., 0., 32.),
            (480., 0., 0., 0.),
        ] {
            let mut chrome = rune::ChromeInsets::default();
            chrome.leading = leading;
            chrome.trailing = trailing;
            chrome.height = height;
            let mut rt = rune::Runtime::new(chrome, scene, (width, 100.), rune::Env::new(true, 1.));
            rt.frame(0.);
            if height == 0. {
                assert!(rt.presented("caption-surfaces").is_none());
                continue;
            }
            for i in 0..3 {
                let [x, y, w, h] = rt.presented(&format!("caption-surface-{i}")).unwrap().0;
                let start = if leading > 0. { 0. } else { width - trailing };
                assert!((x + w / 2. - start - (i as f32 + 0.5) * 46.).abs() < 1.);
                assert!((y + h / 2. - height / 2.).abs() < 1.);
            }
        }
    }
}
