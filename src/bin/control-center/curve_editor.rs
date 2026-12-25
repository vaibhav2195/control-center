//! A fan curve with points that can be dragged.

use std::ops::RangeInclusive;

use control_center_p15::curve::{Curve, Point};
use eframe::egui::emath::RectTransform;
use eframe::egui::{Align2, CursorIcon, FontId, Rect, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};

const TEMPS: RangeInclusive<f32> = 20.0..=95.0;
const HEIGHT: f32 = 190.0;

/// Shows the curve and the current temperature. Returns whether it was edited.
pub fn show(ui: &mut Ui, id: &str, curve: &mut Curve, temp_c: Option<u8>) -> bool {
    let (response, painter) =
        ui.allocate_painter(vec2(ui.available_width(), HEIGHT), Sense::hover());
    let area = Rect::from_min_max(
        response.rect.min + vec2(38.0, 8.0),
        response.rect.max - vec2(12.0, 22.0),
    );
    let graph = Rect::from_x_y_ranges(TEMPS, 100.0..=0.0);
    let to_screen = RectTransform::from_to(graph, area);
    let to_graph = to_screen.inverse();

    let visuals = ui.visuals().clone();
    let grid = Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.35));
    let label = |at, align, text: String| {
        painter.text(
            at,
            align,
            text,
            FontId::proportional(11.0),
            visuals.weak_text_color(),
        );
    };
    for percent in [0, 25, 50, 75, 100] {
        let y = to_screen * pos2(*TEMPS.start(), percent as f32);
        painter.hline(area.x_range(), y.y, grid);
        label(
            y - vec2(6.0, 0.0),
            Align2::RIGHT_CENTER,
            format!("{percent} %"),
        );
    }
    for temp in (30..=90).step_by(20) {
        let x = to_screen * pos2(temp as f32, 0.0);
        painter.vline(x.x, area.y_range(), grid);
        label(x + vec2(0.0, 5.0), Align2::CENTER_TOP, format!("{temp} °C"));
    }

    // Drag first, so that the line is drawn where the points end up.
    let mut changed = false;
    let mut handles = Vec::new();
    for index in 0..curve.points().len() {
        let on_screen = |p: Point| to_screen * pos2(f32::from(p.temp_c), f32::from(p.percent));
        let hit = Rect::from_center_size(on_screen(curve.points()[index]), Vec2::splat(22.0));
        let handle = ui
            .interact(hit, ui.scope_id().with((id, index)), Sense::drag())
            .on_hover_cursor(CursorIcon::Grab);
        if let Some(pointer) = handle.interact_pointer_pos().filter(|_| handle.dragged()) {
            let at = to_graph * pointer;
            let before = curve.points()[index];
            let to = Point {
                temp_c: at.x.round().clamp(0.0, 255.0) as u8,
                percent: at.y.round().clamp(0.0, 100.0) as u8,
            };
            curve.move_point(index, to);
            changed |= curve.points()[index] != before;
        }
        let point = curve.points()[index];
        let active = handle.dragged() || handle.hovered();
        handles.push((on_screen(point), active));
        if active {
            handle.on_hover_text(format!("{} °C → {} %", point.temp_c, point.percent));
        }
    }

    let accent = visuals.selection.bg_fill;
    let line = (*TEMPS.start() as u8..=*TEMPS.end() as u8)
        .map(|t| to_screen * pos2(f32::from(t), f32::from(curve.percent_at(t))))
        .collect();
    painter.add(Shape::line(line, Stroke::new(2.5, accent)));
    for (center, active) in handles {
        let radius = if active { 7.0 } else { 5.0 };
        painter.circle(
            center,
            radius,
            accent,
            Stroke::new(1.5, visuals.strong_text_color()),
        );
    }
    if let Some(temp) = temp_c {
        let x = f32::from(temp).clamp(*TEMPS.start(), *TEMPS.end());
        let now = to_screen * pos2(x, f32::from(curve.percent_at(temp)));
        painter.vline(
            now.x,
            area.y_range(),
            Stroke::new(1.0, visuals.warn_fg_color),
        );
        painter.circle_filled(now, 3.5, visuals.warn_fg_color);
    }
    changed
}
