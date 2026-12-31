use crate::theme::InkPalette;
use eframe::egui::{self, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Stroke, Vec2};
use std::f32::consts::{PI, TAU};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Icon {
    BookOpen,
    GridView,
    ArrowLeft,
    UploadFile,
    FolderUpload,
    Compare,
    Bolt,
    Settings,
    Sun,
    Moon,
    FolderOpen,
    History,
    PdfFile,
    Trash,
    DocScanner,
    CheckCircle,
    SyncSpin(f32),
    CircleOutline,
    Close,
    SwapHoriz,
    Sparkles,
    SaveAs,
    FindInPage,
    BookmarkAdd,
    ChevronLeft,
    ChevronRight,
    Edit,
    InfoCircle,
    Plus,
    Minus,
    TaskAlt,
    Bookmarks,
    Speed,
    Psychology,
    ListAlt,
    Analytics,
    Verified,
    NetworkCheck,
    Check,
    Tune,
    ArrowUp,
    ArrowDown,
    Download,
    Refresh,
    Search,
    ShieldCheck,
    Library,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolKind {
    TocAuto,
    Split,
    Audit,
    Zotero,
    Merge,
    Compress,
}

fn draw_arc(
    painter: &Painter,
    center: Pos2,
    radius: f32,
    start_rad: f32,
    end_rad: f32,
    steps: usize,
    stroke: Stroke,
) {
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start_rad + (end_rad - start_rad) * t;
        pts.push(Pos2::new(center.x + radius * a.cos(), center.y + radius * a.sin()));
    }
    painter.add(egui::Shape::line(pts, stroke));
}

pub fn draw_icon(painter: &Painter, center: Pos2, size: f32, icon: Icon, color: Color32) {
    let p = |x: f32, y: f32| Pos2::new(center.x + x * size, center.y + y * size);
    let sw = (size * 0.105).clamp(1.35, 1.85);
    let stroke = Stroke::new(sw, color);
    let thin = Stroke::new((sw * 0.85).max(1.2), color);

    match icon {
        Icon::BookOpen => {
            // Two open book pages meeting at center spine
            painter.line_segment([p(0.0, -0.32), p(0.0, 0.36)], stroke);
            painter.add(egui::Shape::line(
                vec![
                    p(0.0, -0.30),
                    p(-0.18, -0.36),
                    p(-0.42, -0.32),
                    p(-0.42, 0.30),
                    p(-0.18, 0.28),
                    p(0.0, 0.36),
                ],
                stroke,
            ));
            painter.add(egui::Shape::line(
                vec![
                    p(0.0, -0.30),
                    p(0.18, -0.36),
                    p(0.42, -0.32),
                    p(0.42, 0.30),
                    p(0.18, 0.28),
                    p(0.0, 0.36),
                ],
                stroke,
            ));
        }
        Icon::GridView => {
            let s = size * 0.32;
            let off = size * 0.22;
            let cr = CornerRadius::same(2);
            for (dx, dy) in [(-off, -off), (off, -off), (-off, off), (off, off)] {
                let r = Rect::from_center_size(Pos2::new(center.x + dx, center.y + dy), Vec2::splat(s));
                painter.rect_stroke(r, cr, stroke, egui::StrokeKind::Middle);
            }
        }
        Icon::ArrowLeft => {
            painter.line_segment([p(0.36, 0.0), p(-0.34, 0.0)], stroke);
            painter.add(egui::Shape::line(vec![p(-0.04, -0.30), p(-0.34, 0.0), p(-0.04, 0.30)], stroke));
        }
        Icon::UploadFile => {
            // Document outline with folded corner + up arrow
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.30, -0.42),
                    p(0.10, -0.42),
                    p(0.32, -0.20),
                    p(0.32, 0.42),
                    p(-0.30, 0.42),
                ],
                stroke,
            ));
            painter.add(egui::Shape::line(vec![p(0.10, -0.42), p(0.10, -0.20), p(0.32, -0.20)], thin));
            painter.line_segment([p(0.0, 0.24), p(0.0, -0.06)], stroke);
            painter.add(egui::Shape::line(vec![p(-0.14, 0.08), p(0.0, -0.06), p(0.14, 0.08)], stroke));
        }
        Icon::FolderUpload => {
            // Filled document card look with crisp upload arrow inside (used inside dropzone circle)
            let doc = Rect::from_center_size(center, Vec2::new(size * 0.64, size * 0.80));
            painter.rect_stroke(doc, CornerRadius::same(3), Stroke::new((sw * 1.1).min(2.4), color), egui::StrokeKind::Middle);
            // Folded top-right notch hint
            painter.line_segment([p(0.08, -0.40), p(0.32, -0.18)], stroke);
            // Up arrow
            let arrow_s = Stroke::new((sw * 1.15).min(2.4), color);
            painter.line_segment([p(0.0, 0.24), p(0.0, -0.12)], arrow_s);
            painter.add(egui::Shape::line(vec![p(-0.15, 0.03), p(0.0, -0.12), p(0.15, 0.03)], arrow_s));
        }
        Icon::Compare => {
            let r = Rect::from_center_size(center, Vec2::new(size * 0.78, size * 0.72));
            painter.rect_stroke(r, CornerRadius::same(2), stroke, egui::StrokeKind::Middle);
            painter.line_segment([p(0.0, -0.36), p(0.0, 0.36)], stroke);
            painter.line_segment([p(-0.26, -0.12), p(-0.10, -0.12)], thin);
            painter.line_segment([p(-0.26, 0.08), p(-0.10, 0.08)], thin);
            painter.line_segment([p(0.10, -0.12), p(0.26, -0.12)], thin);
            painter.line_segment([p(0.10, 0.08), p(0.26, 0.08)], thin);
        }
        Icon::Bolt => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(0.06, -0.44),
                    p(-0.30, 0.06),
                    p(-0.02, 0.06),
                    p(-0.08, 0.44),
                    p(0.30, -0.06),
                    p(0.02, -0.06),
                ],
                stroke,
            ));
        }
        Icon::Settings => {
            painter.circle_stroke(center, size * 0.16, stroke);
            painter.circle_stroke(center, size * 0.31, thin);
            for i in 0..8 {
                let a = i as f32 * (TAU / 8.0);
                let p0 = Pos2::new(center.x + a.cos() * size * 0.31, center.y + a.sin() * size * 0.31);
                let p1 = Pos2::new(center.x + a.cos() * size * 0.44, center.y + a.sin() * size * 0.44);
                painter.line_segment([p0, p1], stroke);
            }
        }
        Icon::Sun => {
            painter.circle_stroke(center, size * 0.20, stroke);
            for i in 0..8 {
                let a = i as f32 * (TAU / 8.0);
                let p0 = Pos2::new(center.x + a.cos() * size * 0.31, center.y + a.sin() * size * 0.31);
                let p1 = Pos2::new(center.x + a.cos() * size * 0.44, center.y + a.sin() * size * 0.44);
                painter.line_segment([p0, p1], stroke);
            }
        }
        Icon::Moon => {
            // Exact circle-circle intersection crescent (outer C1=(0,0) R1=0.40, inner C2=(0.20,-0.16) R2=0.32)
            let r1 = size * 0.40;
            let r2 = size * 0.32;
            let dx = size * 0.20;
            let dy = -size * 0.16;
            let d = (dx * dx + dy * dy).sqrt();
            let theta = dy.atan2(dx);
            let a1 = ((r1 * r1 + d * d - r2 * r2) / (2.0 * r1 * d)).clamp(-1.0, 1.0).acos();
            let a2 = ((r2 * r2 + d * d - r1 * r1) / (2.0 * r2 * d)).clamp(-1.0, 1.0).acos();
            let c2 = Pos2::new(center.x + dx, center.y + dy);

            let mut pts = Vec::with_capacity(28);
            let outer_start = theta + a1;
            let outer_end = theta + TAU - a1;
            for i in 0..=16 {
                let t = i as f32 / 16.0;
                let a = outer_start + (outer_end - outer_start) * t;
                pts.push(Pos2::new(center.x + r1 * a.cos(), center.y + r1 * a.sin()));
            }
            let inner_start = theta + PI + a2;
            let inner_end = theta + PI - a2;
            for i in 1..12 {
                let t = i as f32 / 12.0;
                let a = inner_start + (inner_end - inner_start) * t;
                pts.push(Pos2::new(c2.x + r2 * a.cos(), c2.y + r2 * a.sin()));
            }
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::FolderOpen => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.42, -0.32),
                    p(-0.08, -0.32),
                    p(0.02, -0.18),
                    p(0.36, -0.18),
                    p(0.36, -0.02),
                    p(-0.28, -0.02),
                    p(-0.42, 0.32),
                ],
                thin,
            ));
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.42, 0.32),
                    p(-0.28, -0.02),
                    p(0.44, -0.02),
                    p(0.32, 0.32),
                ],
                stroke,
            ));
        }
        Icon::History => {
            draw_arc(painter, center, size * 0.37, -0.78 * PI, 1.05 * PI, 18, stroke);
            // Arrowhead on top-left of arc
            painter.add(egui::Shape::line(vec![p(-0.38, -0.34), p(-0.34, -0.14), p(-0.14, -0.18)], stroke));
            // Clock hands
            painter.line_segment([center, p(0.0, -0.20)], stroke);
            painter.line_segment([center, p(0.16, 0.10)], stroke);
        }
        Icon::PdfFile => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.32, -0.42),
                    p(0.10, -0.42),
                    p(0.32, -0.20),
                    p(0.32, 0.42),
                    p(-0.32, 0.42),
                ],
                stroke,
            ));
            painter.add(egui::Shape::line(vec![p(0.10, -0.42), p(0.10, -0.20), p(0.32, -0.20)], thin));
            painter.line_segment([p(-0.16, 0.04), p(0.16, 0.04)], thin);
            painter.line_segment([p(-0.16, 0.22), p(0.10, 0.22)], thin);
        }
        Icon::Trash => {
            painter.line_segment([p(-0.36, -0.24), p(0.36, -0.24)], stroke);
            painter.add(egui::Shape::line(
                vec![p(-0.14, -0.24), p(-0.14, -0.38), p(0.14, -0.38), p(0.14, -0.24)],
                stroke,
            ));
            painter.add(egui::Shape::closed_line(
                vec![p(-0.28, -0.24), p(-0.24, 0.38), p(0.24, 0.38), p(0.28, -0.24)],
                stroke,
            ));
            painter.line_segment([p(-0.09, -0.08), p(-0.09, 0.22)], thin);
            painter.line_segment([p(0.09, -0.08), p(0.09, 0.22)], thin);
        }
        Icon::DocScanner => {
            let l = 0.18;
            // 4 scan frame corners
            for (sx, sy) in [(-1.0_f32, -1.0_f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let cx = 0.42 * sx;
                let cy = 0.42 * sy;
                painter.line_segment([p(cx, cy), p(cx - l * sx, cy)], stroke);
                painter.line_segment([p(cx, cy), p(cx, cy - l * sy)], stroke);
            }
            // Inner doc box & lines
            let inner = Rect::from_center_size(center, Vec2::new(size * 0.44, size * 0.50));
            painter.rect_stroke(inner, CornerRadius::same(2), thin, egui::StrokeKind::Middle);
            painter.line_segment([p(-0.12, -0.10), p(0.12, -0.10)], stroke);
            painter.line_segment([p(-0.12, 0.02), p(0.12, 0.02)], stroke);
            painter.line_segment([p(-0.12, 0.14), p(0.06, 0.14)], stroke);
        }
        Icon::CheckCircle => {
            painter.circle_stroke(center, size * 0.40, stroke);
            painter.add(egui::Shape::line(vec![p(-0.18, 0.02), p(-0.04, 0.16), p(0.20, -0.14)], stroke));
        }
        Icon::SyncSpin(angle) => {
            let r = size * 0.36;
            draw_arc(painter, center, r, angle, angle + 0.72 * PI, 12, stroke);
            draw_arc(painter, center, r, angle + PI, angle + 1.72 * PI, 12, stroke);
            // Arrowheads at ends
            for a in [angle + 0.72 * PI, angle + 1.72 * PI] {
                let tip = Pos2::new(center.x + r * a.cos(), center.y + r * a.sin());
                let tx = -a.sin();
                let ty = a.cos();
                let nx = a.cos();
                let ny = a.sin();
                let k = size * 0.13;
                let a1 = Pos2::new(tip.x - tx * k - nx * k * 0.7, tip.y - ty * k - ny * k * 0.7);
                let a2 = Pos2::new(tip.x - tx * k + nx * k * 0.7, tip.y - ty * k + ny * k * 0.7);
                painter.add(egui::Shape::line(vec![a1, tip, a2], stroke));
            }
        }
        Icon::CircleOutline => {
            painter.circle_stroke(center, size * 0.38, stroke);
        }
        Icon::Close => {
            painter.line_segment([p(-0.28, -0.28), p(0.28, 0.28)], stroke);
            painter.line_segment([p(0.28, -0.28), p(-0.28, 0.28)], stroke);
        }
        Icon::SwapHoriz => {
            painter.line_segment([p(-0.34, -0.16), p(0.34, -0.16)], stroke);
            painter.add(egui::Shape::line(vec![p(0.16, -0.32), p(0.34, -0.16), p(0.16, 0.0)], stroke));
            painter.line_segment([p(0.34, 0.16), p(-0.34, 0.16)], stroke);
            painter.add(egui::Shape::line(vec![p(-0.16, 0.0), p(-0.34, 0.16), p(-0.16, 0.32)], stroke));
        }
        Icon::Sparkles => {
            // Large 4-point star
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.06, -0.40),
                    p(0.04, -0.10),
                    p(0.34, 0.0),
                    p(0.04, 0.10),
                    p(-0.06, 0.40),
                    p(-0.16, 0.10),
                    p(-0.44, 0.0),
                    p(-0.16, -0.10),
                ],
                thin,
            ));
            // Small secondary star top-right
            painter.line_segment([p(0.30, -0.40), p(0.30, -0.18)], stroke);
            painter.line_segment([p(0.19, -0.29), p(0.41, -0.29)], stroke);
        }
        Icon::SaveAs => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.38, -0.38),
                    p(0.20, -0.38),
                    p(0.38, -0.20),
                    p(0.38, 0.38),
                    p(-0.38, 0.38),
                ],
                stroke,
            ));
            painter.add(egui::Shape::line(
                vec![p(-0.18, -0.38), p(-0.18, -0.12), p(0.14, -0.12), p(0.14, -0.38)],
                thin,
            ));
            painter.rect_stroke(
                Rect::from_min_max(p(-0.20, 0.08), p(0.20, 0.38)),
                CornerRadius::ZERO,
                thin,
                egui::StrokeKind::Middle,
            );
        }
        Icon::FindInPage => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.34, -0.42),
                    p(0.08, -0.42),
                    p(0.28, -0.22),
                    p(0.28, 0.38),
                    p(-0.34, 0.38),
                ],
                thin,
            ));
            let lc = p(0.06, 0.06);
            painter.circle_stroke(lc, size * 0.16, stroke);
            painter.line_segment([p(0.18, 0.18), p(0.38, 0.38)], stroke);
        }
        Icon::BookmarkAdd => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.28, -0.40),
                    p(0.28, -0.40),
                    p(0.28, 0.40),
                    p(0.0, 0.20),
                    p(-0.28, 0.40),
                ],
                stroke,
            ));
            painter.line_segment([p(0.0, -0.20), p(0.0, 0.04)], thin);
            painter.line_segment([p(-0.12, -0.08), p(0.12, -0.08)], thin);
        }
        Icon::ChevronLeft => {
            painter.add(egui::Shape::line(vec![p(0.14, -0.30), p(-0.16, 0.0), p(0.14, 0.30)], stroke));
        }
        Icon::ChevronRight => {
            painter.add(egui::Shape::line(vec![p(-0.14, -0.30), p(0.16, 0.0), p(-0.14, 0.30)], stroke));
        }
        Icon::Edit => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.34, 0.36),
                    p(-0.26, 0.10),
                    p(0.20, -0.36),
                    p(0.38, -0.18),
                    p(-0.08, 0.28),
                ],
                stroke,
            ));
            painter.line_segment([p(0.08, -0.24), p(0.26, -0.06)], thin);
        }
        Icon::InfoCircle => {
            painter.circle_stroke(center, size * 0.40, stroke);
            painter.circle_filled(p(0.0, -0.18), (sw * 0.65).max(1.0), color);
            painter.line_segment([p(0.0, -0.02), p(0.0, 0.22)], stroke);
        }
        Icon::Plus => {
            painter.line_segment([p(-0.30, 0.0), p(0.30, 0.0)], stroke);
            painter.line_segment([p(0.0, -0.30), p(0.0, 0.30)], stroke);
        }
        Icon::Minus => {
            painter.line_segment([p(-0.30, 0.0), p(0.30, 0.0)], stroke);
        }
        Icon::TaskAlt => {
            painter.circle_stroke(center, size * 0.38, stroke);
            painter.add(egui::Shape::line(vec![p(-0.16, 0.02), p(-0.02, 0.16), p(0.28, -0.20)], stroke));
        }
        Icon::Bookmarks => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(-0.34, -0.28),
                    p(0.16, -0.28),
                    p(0.16, 0.42),
                    p(-0.09, 0.24),
                    p(-0.34, 0.42),
                ],
                stroke,
            ));
            painter.add(egui::Shape::line(
                vec![p(-0.16, -0.40), p(0.32, -0.40), p(0.32, 0.26)],
                thin,
            ));
        }
        Icon::Speed => {
            draw_arc(painter, p(0.0, 0.08), size * 0.38, PI, TAU, 16, stroke);
            painter.line_segment([p(-0.38, 0.08), p(-0.38, 0.24)], stroke);
            painter.line_segment([p(0.38, 0.08), p(0.38, 0.24)], stroke);
            painter.line_segment([p(-0.38, 0.24), p(0.38, 0.24)], thin);
            painter.line_segment([p(0.0, 0.12), p(0.22, -0.14)], stroke);
            painter.circle_filled(p(0.0, 0.12), (sw * 0.9).max(1.4), color);
        }
        Icon::Psychology => {
            // Stylized head / AI circuit bulb outline
            draw_arc(painter, p(0.0, -0.08), size * 0.30, -1.15 * PI, 0.15 * PI, 16, stroke);
            painter.add(egui::Shape::line(
                vec![p(-0.24, 0.10), p(-0.18, 0.36), p(0.18, 0.36), p(0.24, 0.10)],
                stroke,
            ));
            painter.circle_stroke(p(0.0, -0.08), size * 0.11, thin);
            painter.line_segment([p(0.0, -0.26), p(0.0, -0.19)], thin);
            painter.line_segment([p(0.0, 0.03), p(0.0, 0.12)], thin);
        }
        Icon::ListAlt => {
            let r = Rect::from_center_size(center, Vec2::splat(size * 0.78));
            painter.rect_stroke(r, CornerRadius::same(2), stroke, egui::StrokeKind::Middle);
            for dy in [-0.18_f32, 0.0, 0.18] {
                painter.circle_filled(p(-0.20, dy), (sw * 0.6).max(1.0), color);
                painter.line_segment([p(-0.08, dy), p(0.24, dy)], thin);
            }
        }
        Icon::Analytics => {
            let r = Rect::from_center_size(center, Vec2::splat(size * 0.78));
            painter.rect_stroke(r, CornerRadius::same(2), stroke, egui::StrokeKind::Middle);
            painter.line_segment([p(-0.18, 0.22), p(-0.18, 0.02)], stroke);
            painter.line_segment([p(0.0, 0.22), p(0.0, -0.16)], stroke);
            painter.line_segment([p(0.18, 0.22), p(0.18, -0.06)], stroke);
        }
        Icon::Verified => {
            // Badge / shield with checkmark
            painter.circle_stroke(center, size * 0.38, stroke);
            painter.add(egui::Shape::line(vec![p(-0.16, 0.02), p(-0.03, 0.15), p(0.18, -0.12)], stroke));
            for i in 0..8 {
                let a = i as f32 * (TAU / 8.0);
                let p0 = Pos2::new(center.x + a.cos() * size * 0.38, center.y + a.sin() * size * 0.38);
                let p1 = Pos2::new(center.x + a.cos() * size * 0.44, center.y + a.sin() * size * 0.44);
                painter.line_segment([p0, p1], thin);
            }
        }
        Icon::NetworkCheck => {
            draw_arc(painter, p(0.0, 0.24), size * 0.46, -0.78 * PI, -0.22 * PI, 12, stroke);
            draw_arc(painter, p(0.0, 0.24), size * 0.30, -0.76 * PI, -0.24 * PI, 10, stroke);
            painter.circle_filled(p(0.0, 0.22), (sw * 0.95).max(1.5), color);
            // Tiny check on bottom-right
            painter.add(egui::Shape::line(vec![p(0.16, 0.16), p(0.24, 0.26), p(0.40, 0.08)], thin));
        }
        Icon::Check => {
            painter.add(egui::Shape::line(vec![p(-0.30, 0.02), p(-0.06, 0.26), p(0.32, -0.22)], stroke));
        }
        Icon::Tune => {
            for (y, kx) in [(-0.24_f32, -0.12_f32), (0.0, 0.16), (0.24, -0.06)] {
                painter.line_segment([p(-0.38, y), p(kx - 0.10, y)], stroke);
                painter.line_segment([p(kx + 0.10, y), p(0.38, y)], stroke);
                painter.circle_stroke(p(kx, y), size * 0.09, stroke);
            }
        }
        Icon::ArrowUp => {
            painter.line_segment([p(0.0, 0.34), p(0.0, -0.32)], stroke);
            painter.add(egui::Shape::line(vec![p(-0.26, -0.06), p(0.0, -0.32), p(0.26, -0.06)], stroke));
        }
        Icon::ArrowDown => {
            painter.line_segment([p(0.0, -0.34), p(0.0, 0.32)], stroke);
            painter.add(egui::Shape::line(vec![p(-0.26, 0.06), p(0.0, 0.32), p(0.26, 0.06)], stroke));
        }
        Icon::Download => {
            painter.line_segment([p(0.0, -0.36), p(0.0, 0.16)], stroke);
            painter.add(egui::Shape::line(vec![p(-0.22, -0.06), p(0.0, 0.16), p(0.22, -0.06)], stroke));
            painter.add(egui::Shape::line(
                vec![p(-0.36, 0.18), p(-0.36, 0.36), p(0.36, 0.36), p(0.36, 0.18)],
                stroke,
            ));
        }
        Icon::Refresh => {
            draw_arc(painter, center, size * 0.34, -0.82 * PI, 0.72 * PI, 16, stroke);
            painter.add(egui::Shape::line(vec![p(0.18, -0.36), p(0.36, -0.22), p(0.14, -0.14)], stroke));
        }
        Icon::Search => {
            let c_lens = p(-0.08, -0.08);
            painter.circle_stroke(c_lens, size * 0.28, stroke);
            painter.line_segment([p(0.12, 0.12), p(0.38, 0.38)], stroke);
        }
        Icon::ShieldCheck => {
            painter.add(egui::Shape::closed_line(
                vec![
                    p(0.0, -0.42),
                    p(0.34, -0.28),
                    p(0.32, 0.08),
                    p(0.0, 0.42),
                    p(-0.32, 0.08),
                    p(-0.34, -0.28),
                ],
                stroke,
            ));
            painter.add(egui::Shape::line(
                vec![p(-0.14, 0.02), p(-0.02, 0.14), p(0.18, -0.10)],
                stroke,
            ));
        }
        Icon::Library => {
            // Three vertical book spines on a shelf
            painter.rect_stroke(
                Rect::from_min_max(p(-0.40, -0.34), p(-0.18, 0.34)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.rect_stroke(
                Rect::from_min_max(p(-0.12, -0.40), p(0.10, 0.34)),
                CornerRadius::same(1),
                stroke,
                egui::StrokeKind::Middle,
            );
            painter.add(egui::Shape::closed_line(
                vec![
                    p(0.16, -0.32),
                    p(0.34, -0.36),
                    p(0.44, 0.30),
                    p(0.26, 0.34),
                ],
                stroke,
            ));
            painter.line_segment([p(-0.44, 0.38), p(0.44, 0.38)], thin);
        }
    }
}

fn draw_arrowhead(painter: &Painter, tip: Pos2, dir: Vec2, len: f32, stroke: Stroke) {
    let d = dir.normalized();
    let perp = Vec2::new(-d.y, d.x);
    let back = tip - d * len;
    painter.add(egui::Shape::line(
        vec![back + perp * (len * 0.65), tip, back - perp * (len * 0.65)],
        stroke,
    ));
}

pub fn draw_tool_illustration(painter: &Painter, rect: Rect, kind: ToolKind, p: InkPalette) {
    let c = rect.center();
    let ink = Stroke::new(1.45_f32, p.secondary);
    let dark_ink = Stroke::new(1.45_f32, p.on_primary);
    let strong_ink = if p.is_dark() { p.text } else { p.on_primary };
    let paper = p.card;
    let doc_border = Stroke::new(1.15_f32, p.outline_variant);
    let muted_bar = p.surface_container_high;

    match kind {
        ToolKind::TocAuto => {
            // Book page inside box
            let doc = Rect::from_center_size(c, Vec2::new(124.0, 74.0));
            painter.rect(doc, CornerRadius::same(7), paper, doc_border, egui::StrokeKind::Inside);

            // V-notched #A5D1FF/#2D5B8F bookmark ribbon INSIDE top-right edge
            let rx0 = doc.right() - 22.0;
            let rx1 = doc.right() - 10.0;
            let ry0 = doc.top() + 1.0;
            let ry1 = doc.top() + 24.0;
            let rmid = (rx0 + rx1) * 0.5;
            let ribbon_pts = vec![
                Pos2::new(rx0, ry0),
                Pos2::new(rx1, ry0),
                Pos2::new(rx1, ry1),
                Pos2::new(rmid, ry1 - 5.0),
                Pos2::new(rx0, ry1),
            ];
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(rx0, ry0),
                    Pos2::new(rx1, ry0),
                    Pos2::new(rx1, ry1),
                    Pos2::new(rmid, ry1 - 5.0),
                ],
                p.primary,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::convex_polygon(
                vec![
                    Pos2::new(rx0, ry0),
                    Pos2::new(rmid, ry1 - 5.0),
                    Pos2::new(rx0, ry1),
                ],
                p.primary,
                Stroke::NONE,
            ));
            painter.add(egui::Shape::line(ribbon_pts, Stroke::new(1.15_f32, p.secondary)));

            // 4 TOC lines: chapter markers + title bars + dotted leaders + right blue page pills
            let rows: &[(f32, f32, bool)] = &[
                (0.0, 44.0, true),
                (10.0, 34.0, false),
                (10.0, 28.0, false),
                (0.0, 40.0, true),
            ];
            for (idx, &(indent, bar_w, is_h1)) in rows.iter().enumerate() {
                let y = doc.top() + 17.0 + idx as f32 * 13.5;
                let x0 = doc.left() + 13.0 + indent;
                let marker_col = if is_h1 { strong_ink } else { p.secondary };
                painter.circle_filled(Pos2::new(x0, y), if is_h1 { 2.4 } else { 1.8 }, marker_col);

                let bar_rect = Rect::from_min_size(
                    Pos2::new(x0 + 6.0, y - 2.0),
                    Vec2::new(bar_w, 4.0),
                );
                painter.rect_filled(
                    bar_rect,
                    CornerRadius::same(2),
                    if is_h1 { strong_ink } else { p.outline_variant },
                );

                let page_pill = Rect::from_min_size(
                    Pos2::new(doc.right() - 28.0, y - 2.5),
                    Vec2::new(15.0, 5.0),
                );
                // Dotted leaders
                let mut dx = bar_rect.right() + 5.0;
                let dot_end = page_pill.left() - 4.0;
                while dx < dot_end {
                    painter.circle_filled(Pos2::new(dx, y), 0.9, p.outline_variant);
                    dx += 4.2;
                }
                painter.rect_filled(
                    page_pill,
                    CornerRadius::same(2),
                    if is_h1 { p.primary } else { p.primary_container },
                );
            }
        }
        ToolKind::Split => {
            let left = Rect::from_center_size(Pos2::new(c.x - 40.0, c.y), Vec2::new(42.0, 56.0));
            let right = Rect::from_center_size(Pos2::new(c.x + 40.0, c.y), Vec2::new(42.0, 56.0));
            for (idx, r) in [left, right].iter().enumerate() {
                painter.rect(*r, CornerRadius::same(6), paper, ink, egui::StrokeKind::Inside);
                // Content lines
                let top_bar = Rect::from_min_size(Pos2::new(r.left() + 7.0, r.top() + 10.0), Vec2::new(22.0, 3.8));
                painter.rect_filled(top_bar, CornerRadius::same(2), strong_ink);
                for i in 0..2 {
                    let y = r.top() + 20.0 + i as f32 * 8.0;
                    let w = if i == 0 { 28.0 } else { 20.0 };
                    painter.rect_filled(
                        Rect::from_min_size(Pos2::new(r.left() + 7.0, y), Vec2::new(w, 3.2)),
                        CornerRadius::same(2),
                        muted_bar,
                    );
                }
                // Blue pill tag at bottom of both split pages
                let tag = Rect::from_min_size(
                    Pos2::new(r.left() + 7.0, r.bottom() - 13.0),
                    Vec2::new(28.0, 6.0),
                );
                painter.rect_filled(
                    tag,
                    CornerRadius::same(3),
                    if idx == 0 { p.primary_container } else { p.primary },
                );
            }
            // Vertical dashed cut line BEHIND center circle
            let dash_stroke = Stroke::new(1.4_f32, p.secondary);
            let mut y = c.y - 34.0;
            while y < c.y + 34.0 {
                let y2 = (y + 4.5).min(c.y + 34.0);
                painter.line_segment([Pos2::new(c.x, y), Pos2::new(c.x, y2)], dash_stroke);
                y += 8.0;
            }
            // Center #A5D1FF / #2D5B8F circle
            painter.circle_filled(c, 11.0, p.primary);
            painter.circle_stroke(c, 11.0, Stroke::new(1.4_f32, p.secondary));
            painter.line_segment([c + Vec2::new(-3.5, -3.5), c + Vec2::new(3.5, 3.5)], dark_ink);
            painter.line_segment([c + Vec2::new(-3.5, 3.5), c + Vec2::new(3.5, -3.5)], dark_ink);
        }
        ToolKind::Merge => {
            let a = Rect::from_center_size(Pos2::new(c.x - 46.0, c.y - 17.0), Vec2::new(36.0, 26.0));
            let b = Rect::from_center_size(Pos2::new(c.x - 46.0, c.y + 17.0), Vec2::new(36.0, 26.0));
            let out = Rect::from_center_size(Pos2::new(c.x + 38.0, c.y), Vec2::new(50.0, 62.0));
            for r in [a, b] {
                painter.rect(r, CornerRadius::same(5), paper, doc_border, egui::StrokeKind::Inside);
                painter.rect_filled(
                    Rect::from_min_size(r.left_top() + Vec2::new(6.0, 7.0), Vec2::new(16.0, 3.2)),
                    CornerRadius::same(2),
                    strong_ink,
                );
                painter.rect_filled(
                    Rect::from_min_size(r.left_top() + Vec2::new(6.0, 14.0), Vec2::new(22.0, 3.0)),
                    CornerRadius::same(2),
                    muted_bar,
                );
            }
            painter.rect(out, CornerRadius::same(6), paper, ink, egui::StrokeKind::Inside);

            // Merge paths with crisp arrowhead
            let join = Pos2::new(c.x - 6.0, c.y);
            let arrow_tip = Pos2::new(out.left() - 4.0, c.y);
            painter.add(egui::Shape::line(
                vec![a.right_center() + Vec2::new(3.0, 0.0), Pos2::new(c.x - 16.0, a.center().y), join],
                ink,
            ));
            painter.add(egui::Shape::line(
                vec![b.right_center() + Vec2::new(3.0, 0.0), Pos2::new(c.x - 16.0, b.center().y), join],
                ink,
            ));
            painter.line_segment([join, arrow_tip], ink);
            draw_arrowhead(painter, arrow_tip, Vec2::new(1.0, 0.0), 6.0, ink);

            // Inside merged doc: 2 colored highlight bars (#D6EAFF, #A5D1FF) + dark/soft lines
            painter.rect_filled(
                Rect::from_min_size(out.left_top() + Vec2::new(7.0, 10.0), Vec2::new(22.0, 4.0)),
                CornerRadius::same(2),
                strong_ink,
            );
            painter.rect_filled(
                Rect::from_min_size(out.left_top() + Vec2::new(7.0, 19.0), Vec2::new(36.0, 9.0)),
                CornerRadius::same(3),
                p.primary_container,
            );
            painter.rect_filled(
                Rect::from_min_size(out.left_top() + Vec2::new(7.0, 32.0), Vec2::new(36.0, 9.0)),
                CornerRadius::same(3),
                p.primary,
            );
            painter.rect_filled(
                Rect::from_min_size(out.left_top() + Vec2::new(7.0, 46.0), Vec2::new(26.0, 3.5)),
                CornerRadius::same(2),
                muted_bar,
            );
        }
        ToolKind::Audit => {
            // PDF document with 3 outline health rows + crisp green check shield in bottom-right
            let doc = Rect::from_center_size(Pos2::new(c.x - 8.0, c.y), Vec2::new(82.0, 68.0));
            painter.rect(doc, CornerRadius::same(7), paper, doc_border, egui::StrokeKind::Inside);
            for (idx, (indent, w, ok)) in [(0.0, 38.0, true), (8.0, 30.0, true), (8.0, 26.0, false)].iter().enumerate() {
                let y = doc.top() + 18.0 + idx as f32 * 16.0;
                let x0 = doc.left() + 12.0 + indent;
                let dot_col = if *ok { p.success } else { p.secondary };
                painter.circle_filled(Pos2::new(x0, y), 2.5, dot_col);
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(x0 + 7.0, y - 2.0), Vec2::new(*w, 4.0)),
                    CornerRadius::same(2),
                    if idx == 0 { strong_ink } else { p.outline_variant },
                );
            }
            // Floating green verified shield badge at bottom-right
            let badge_c = Pos2::new(doc.right() + 4.0, doc.bottom() - 16.0);
            painter.circle_filled(badge_c, 16.0, p.success_container);
            painter.circle_stroke(badge_c, 16.0, Stroke::new(1.5_f32, p.success));
            draw_icon(painter, badge_c, 18.0, Icon::Check, p.success);
        }
        ToolKind::Zotero => {
            // Left stylized Zotero Z card + arrow into stacked library books
            let zcard = Rect::from_center_size(Pos2::new(c.x - 42.0, c.y), Vec2::new(42.0, 52.0));
            painter.rect(zcard, CornerRadius::same(7), paper, ink, egui::StrokeKind::Inside);
            let zbadge = Rect::from_center_size(zcard.center(), Vec2::new(26.0, 26.0));
            painter.rect_filled(zbadge, CornerRadius::same(6), p.primary_container);
            painter.text(
                zbadge.center(),
                egui::Align2::CENTER_CENTER,
                "Z",
                FontId::monospace(15.0),
                p.secondary,
            );

            // Link arrow ->
            let al = Pos2::new(c.x - 14.0, c.y);
            let ar = Pos2::new(c.x + 10.0, c.y);
            painter.line_segment([al, ar], ink);
            draw_arrowhead(painter, ar, Vec2::new(1.0, 0.0), 5.5, ink);

            // Right stacked library items (3 neat book cards)
            for (i, fill) in [p.primary_container, p.primary, paper].iter().enumerate() {
                let b = Rect::from_center_size(
                    Pos2::new(c.x + 42.0, c.y - 19.0 + i as f32 * 19.0),
                    Vec2::new(48.0, 14.0),
                );
                painter.rect(
                    b,
                    CornerRadius::same(4),
                    *fill,
                    if i == 1 {
                        Stroke::new(1.2_f32, p.secondary)
                    } else {
                        doc_border
                    },
                    egui::StrokeKind::Inside,
                );
                painter.rect_filled(
                    Rect::from_min_size(Pos2::new(b.left() + 6.0, b.center().y - 1.8), Vec2::new(26.0, 3.6)),
                    CornerRadius::same(2),
                    match i {
                        0 => p.on_primary_container,
                        1 => p.on_primary,
                        _ => muted_bar,
                    },
                );
            }
        }
        ToolKind::Compress => {
            let doc = Rect::from_center_size(c, Vec2::new(56.0, 58.0));
            painter.rect(doc, CornerRadius::same(7), paper, ink, egui::StrokeKind::Inside);

            // 2 stacked blue bars (#D6EAFF, #A5D1FF) above pill-shaped -65% badge
            painter.rect_filled(
                Rect::from_min_size(doc.left_top() + Vec2::new(9.0, 10.0), Vec2::new(38.0, 8.0)),
                CornerRadius::same(3),
                p.primary_container,
            );
            painter.rect_filled(
                Rect::from_min_size(doc.left_top() + Vec2::new(9.0, 22.0), Vec2::new(38.0, 8.0)),
                CornerRadius::same(3),
                p.primary,
            );
            let badge = Rect::from_center_size(Pos2::new(c.x, doc.bottom() - 14.0), Vec2::new(36.0, 14.0));
            let (badge_bg, badge_fg) = if p.is_dark() {
                (p.primary, p.on_primary)
            } else {
                (p.on_primary, Color32::WHITE)
            };
            painter.rect_filled(badge, CornerRadius::same(255), badge_bg);
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                "-65%",
                FontId::monospace(8.5),
                badge_fg,
            );

            // Inward arrows in #2D5B8F
            let left_tip = Pos2::new(doc.left() - 8.0, c.y);
            let right_tip = Pos2::new(doc.right() + 8.0, c.y);
            painter.line_segment([left_tip - Vec2::new(18.0, 0.0), left_tip], ink);
            draw_arrowhead(painter, left_tip, Vec2::new(1.0, 0.0), 6.0, ink);
            painter.line_segment([right_tip + Vec2::new(18.0, 0.0), right_tip], ink);
            draw_arrowhead(painter, right_tip, Vec2::new(-1.0, 0.0), 6.0, ink);
        }
    }
}
