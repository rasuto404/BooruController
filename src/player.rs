// The player and its overlays share the session's existing decoder and timeline.
use super::*;

fn glass() -> Frame {
    Frame::new()
        .fill(Color32::from_rgba_unmultiplied(19, 23, 32, 232))
        .corner_radius(22)
        .stroke(Stroke::new(1_f32, Color32::from_white_alpha(38)))
        .inner_margin(Margin::symmetric(18, 12))
}

pub(super) fn phase_label(game: &Game) -> &'static str {
    if game.paused {
        return "Paused";
    }
    match game.phase {
        Phase::First => "Warm-up",
        Phase::Go => "Active",
        Phase::Rest => "Rest",
        Phase::Round => "Between rounds",
        Phase::Finish => "Final interval",
        Phase::Done => "Complete",
        Phase::Denied => "Session ended",
        Phase::Slide => "Slideshow",
    }
}

impl App {
    pub(super) fn full_view(&mut self, ctx: &Context, on: bool) {
        if self.fullscreen == on {
            return;
        }
        self.fullscreen = on;
        ctx.send_viewport_cmd(ViewportCommand::Fullscreen(on));
        ctx.request_repaint();
    }
    pub(super) fn browse_skip(&mut self, back: bool) {
        let (index, n) = match self.page {
            Page::Pictures => (&mut self.picture_index, self.settings.photos.deck().len()),
            Page::Booru => (&mut self.booru.index, self.booru.results.len()),
            _ => return,
        };
        if n > 0 {
            *index = (*index + if back { n - 1 } else { 1 }) % n;
        }
    }

    /// Seconds left in the phase or slide, its progress, and the media opacity.
    /// When the clip on screen decides the end, both follow the clip, and it
    /// fades out over the last second.
    pub(super) fn countdown(&self) -> (f32, f32, f32) {
        let Some(game) = &self.game else {
            return (0., 0., 1.);
        };
        if game.done() {
            return (0., 1., 1.);
        }
        let timer = (game.length - game.phase_time).max(0.);
        let clip = (self.preview.clip_playing(game.image()) == Some(true))
            .then(|| self.preview.movie.as_ref()?.time_left())
            .flatten();
        let left = match clip {
            Some(left) if game.phase == Phase::Slide || left >= timer => left,
            _ => return (timer, (game.phase_time / game.length).clamp(0., 1.), 1.),
        };
        let progress = game.phase_time / (game.phase_time + left).max(0.001);
        (left, progress, (left / 1.).min(1.))
    }

    pub(super) fn stage(&mut self, ui: &mut Ui, height: f32, full: bool) {
        let size = vec2(ui.available_width(), height);
        let (rect, action) = ui.allocate_exact_size(size, Sense::click());
        let radius = if full { 0 } else { 20 };
        ui.painter()
            .rect_filled(rect, radius, Color32::from_rgb(9, 11, 16));
        if !full {
            ui.painter()
                .rect_stroke(rect, radius, Stroke::new(1_f32, BORDER), StrokeKind::Inside);
        }
        let texture = self.preview.texture.as_ref().or_else(|| {
            self.game.as_ref().and_then(|_| self.session_frame.as_ref())
        });
        if let Some(texture) = texture {
            let mut area = rect.shrink(if full { 0. } else { 12. });
            if full
                && self.game.is_none()
                && let Some(bar) = ui.memory(|m| m.area_rect("player-controls"))
            {
                // Equal space above and below keeps the preview centered and clear of the buttons.
                area = area.shrink2(vec2(0., area.bottom() - bar.top() + 12.));
            }
            let src = texture.size_vec2();
            let scale = (area.width() / src.x).min(area.height() / src.y);
            let dst = Rect::from_center_size(area.center(), src * scale);
            let alpha = if self.game.is_some() {
                self.countdown().2
            } else {
                appearance(ui, Id::new("viewer-media"), texture.id())
            };
            Image::new(texture)
                .corner_radius(if full { 0 } else { 10 })
                .tint(Color32::WHITE.gamma_multiply(alpha))
                .paint_at(ui, dst);
        } else if self.game.is_some() {
            return;
        } else if let Some(error) = &self.preview.error {
            ui.put(
                rect.shrink(28.),
                Label::new(RichText::new(error).color(MUTED)).wrap(),
            );
        } else if !full || self.game.as_ref().is_none_or(|g| g.image().is_some()) {
            ui.put(
                Rect::from_center_size(rect.center(), vec2(26., 26.)),
                Spinner::new().color(ORANGE),
            );
        }
        if action.double_clicked() {
            self.full_view(ui.ctx(), !full);
        }
    }

    pub(super) fn update_session_preview(&mut self, ctx: &Context) {
        let game = self.game.as_ref().unwrap();
        let key = game.image();
        if !self.preview.shows(key) {
            if let Some(key) = key {
                if self.preview.texture.is_some() {
                    self.session_frame = self.preview.texture.clone();
                }
                self.preview = self.upcoming.remove(key).unwrap_or_default();
            } else {
                self.session_frame = None;
                self.preview.clear_media();
            }
        }
        self.preview.volume = self.settings.volume * self.countdown().2;
        self.preview.guest_options(self.booru.applied);
        self.preview.update(ctx, key, game.paused);
        self.waiting_for_media = key.is_some() && self.preview.texture.is_none();

        if self.preview.texture.is_some() {
            self.session_frame = None;
        }
        let mut neighbors = Vec::new();
        let len = game.deck.len();
        if len > 1 {
            neighbors.extend([
                game.deck[(game.pos + 1) % len].as_str(),
                game.deck[(game.pos + len - 1) % len].as_str(),
            ]);
        }
        if game.phase != Phase::Slide && let Some(end) = &game.end_pic {
            neighbors.push(end);
        }
        self.upcoming.retain(|path, _| neighbors.contains(&path.as_str()) && Some(path.as_str()) != key);
        for next in neighbors.into_iter().filter(|next| Some(*next) != key) {
            let preview = self.upcoming.entry(next.to_owned()).or_default();
            preview.guest_options(self.booru.applied);
            preview.update(ctx, Some(next), true);
        }
    }

    pub(super) fn fullscreen_player(&mut self, ctx: &Context) {
        let path = if let Some(game) = &self.game {
            game.image().map(str::to_owned)
        } else {
            match self.page {
                Page::Pictures => self.settings.photos.deck().get(self.picture_index).cloned(),
                Page::Booru => self.booru.results.get(self.booru.index).cloned(),
                _ => None,
            }
        };
        if self.game.is_none() && path.is_none() {
            self.full_view(ctx, false);
            return;
        }
        if self.game.is_some() {
            self.update_session_preview(ctx);
        } else {
            self.preview.update(ctx, path.as_deref(), false);
        }
        CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::BLACK))
            .show(ctx, |ui| {
                self.stage(ui, ui.available_height(), true);
            });
        let width = (ctx.screen_rect().width() - 84.).min(680.);
        let (left, progress, _) = self.countdown();
        if let Some(game) = &self.game {
            let color = if game.rest() { MINT } else { ORANGE };
            let pulse = game.opts.pulse;
            let beat = game.beat();
            Area::new("session-hud".into())
                .anchor(Align2::CENTER_TOP, vec2(0., 20.))
                .movable(false)
                .show(ctx, |ui| {
                    let mut frame = glass();
                    if beat == Some(true) && pulse == Pulse::Background {
                        frame = frame.stroke(Stroke::new(3_f32, color));
                    }
                    frame.show(ui, |ui| {
                        ui.set_width(width);
                        ui.horizontal(|ui| {
                            if pulse == Pulse::Circle
                                && let Some(beat) = beat
                            {
                                let (dot, _) =
                                    ui.allocate_exact_size(vec2(20., 20.), Sense::hover());
                                ui.painter().circle_filled(
                                    dot.center(),
                                    if beat { 9. } else { 4. },
                                    color,
                                );
                            }
                            ui.label(
                                RichText::new(phase_label(game))
                                    .color(color)
                                    .size(21.)
                                    .strong(),
                            );
                            if game.warn {
                                secondary(ui, "Final interval may be next");
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let remaining = left.ceil() as u32;
                                if !game.done() {
                                    ui.label(RichText::new(format!("{remaining} s")).strong());
                                }
                                if game.opts.timer {
                                    let s = game.elapsed as u32;
                                    secondary(ui, &format!("{:02}:{:02} elapsed", s / 60, s % 60));
                                }
                            });
                        });
                        if !game.message.is_empty() {
                            ui.label(RichText::new(&game.message).size(17.));
                        }
                        if game.phase == Phase::Slide && self.motion.mode != motion::Mode::Off {
                            let level = self.motion.level.unwrap_or_default() * 100.;
                            secondary(ui, &format!("{}   ·   {level:.0}%", self.motion.label));
                        }
                        ui.add(
                            ProgressBar::new(progress)
                            .fill(color)
                            .desired_height(5.),
                        );
                    });
                });
        }
        Area::new("player-controls".into())
            .movable(false)
            .anchor(Align2::CENTER_BOTTOM, vec2(0., -20.))
            .show(ctx, |ui| {
                glass().show(ui, |ui| {
                    ui.set_max_width(ctx.screen_rect().width() - 80.);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Exit full screen").clicked() {
                            self.full_view(ctx, false);
                        }
                        for (back, label) in [(true, "Previous"), (false, "Next")] {
                            if ui.add_enabled(path.is_some(), Button::new(label)).clicked() {
                                if let Some(game) = &mut self.game {
                                    game.skip(back);
                                } else {
                                    self.browse_skip(back);
                                }
                            }
                        }
                        if let Some(game) = &mut self.game {
                            if !game.done()
                                && action(ui, if game.paused { "Resume" } else { "Pause" })
                                    .clicked()
                            {
                                game.paused = !game.paused;
                            }
                            if !self.session_keys.is_empty() && ui.button("Stop devices").clicked()
                            {
                                self.stop_output();
                            }
                            if ui.button("End session").clicked() {
                                self.end_session();
                                self.full_view(ctx, false);
                            }
                        }
                        self.clip_controls(ui);
                    });
                });
            });
    }
}
