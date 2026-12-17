use eframe::egui::{self, ColorImage, Image, TextureHandle, TextureOptions, Ui};
use rand::Rng;
use std::time::{Duration, Instant};

const BLINK_LENGTH: Duration = Duration::from_millis(130);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Expression {
    Neutral,
    Blink,
    Sad,
}

#[derive(Default)]
pub struct Mascot {
    textures: [Option<TextureHandle>; 3],
    next_blink: Option<Instant>,
}

impl Mascot {
    fn expression(
        &mut self,
        now: Instant,
        reduce_motion: bool,
        cleaning: bool,
    ) -> (Expression, Option<Duration>) {
        if cleaning {
            return (Expression::Sad, None);
        }
        if reduce_motion {
            self.next_blink = None;
            return (Expression::Neutral, None);
        }

        if self
            .next_blink
            .is_none_or(|start| start + BLINK_LENGTH <= now)
        {
            let delay = rand::thread_rng().gen_range(5000..=11000);
            self.next_blink = Some(now + Duration::from_millis(delay));
        }
        let start = self.next_blink.unwrap();
        if now >= start {
            (Expression::Blink, Some(start + BLINK_LENGTH - now))
        } else {
            (Expression::Neutral, Some(start - now))
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cleaning: bool) {
        let (expression, wake) =
            self.expression(Instant::now(), ui.style().animation_time == 0., cleaning);
        if let Some(delay) = wake {
            ui.ctx().request_repaint_after(delay);
        }
        let (slot, name, bytes) = match expression {
            Expression::Neutral => (
                0,
                "Mascot",
                include_bytes!("../packaging/brand.png").as_slice(),
            ),
            Expression::Blink => (
                1,
                "Mascot blinking",
                include_bytes!("../packaging/brand-blink.png").as_slice(),
            ),
            Expression::Sad => (
                2,
                "Mascot teary",
                include_bytes!("../packaging/brand-sad.png").as_slice(),
            ),
        };
        let texture = self.textures[slot].get_or_insert_with(|| {
            let png = eframe::icon_data::from_png_bytes(bytes).expect("embedded mascot cel");
            let size = [png.width as usize, png.height as usize];
            let image = ColorImage::from_rgba_unmultiplied(size, &png.rgba);
            ui.ctx().load_texture(name, image, TextureOptions::LINEAR)
        });
        ui.add(
            Image::new(&*texture)
                .fit_to_exact_size(egui::vec2(38., 38.))
                .corner_radius(11),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blink_ends_on_time_and_respects_reduce_motion() {
        let start = Instant::now();
        let mut mascot = Mascot {
            next_blink: Some(start),
            ..Mascot::default()
        };
        assert_eq!(
            mascot.expression(start, false, false),
            (Expression::Blink, Some(BLINK_LENGTH))
        );
        assert_eq!(
            mascot.expression(start + BLINK_LENGTH, false, false).0,
            Expression::Neutral
        );
        mascot.next_blink = Some(start);
        assert_eq!(
            mascot.expression(start, true, false),
            (Expression::Neutral, None)
        );
        assert!(mascot.next_blink.is_none());
    }

    #[test]
    fn sad_only_while_photos_move_to_trash() {
        let mut mascot = Mascot::default();
        let now = Instant::now();
        assert_eq!(mascot.expression(now, true, true), (Expression::Sad, None));
        assert_eq!(mascot.expression(now, true, false).0, Expression::Neutral);
    }
}
