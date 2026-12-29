use crate::lighting::{MAX_ZONES, RgbColor};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Vec2};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PreviewAngle {
    Iso,
    Front,
    Side,
    Interior,
}

impl PreviewAngle {
    pub const ALL: [(Self, &'static str); 4] = [
        (Self::Iso, "ISO"),
        (Self::Front, "FRONT"),
        (Self::Side, "SIDE"),
        (Self::Interior, "INTERIOR"),
    ];
}

pub struct HologramProps<'a> {
    pub angle: PreviewAngle,
    pub colors: [RgbColor; MAX_ZONES],
    pub enabled: [bool; MAX_ZONES],
    pub zone_limit: usize,
    pub panel_bg: Color32,
    pub border_col: Color32,
    pub text_primary: Color32,
    pub text_muted: Color32,
    pub accent: Color32,
    pub focused_zone: &'a mut Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Self { x, y, z }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CameraPose {
    pub yaw: f32,
    pub pitch: f32,
    pub zoom: f32,
    pub shell_alpha: f32,
    pub interior_alpha: f32,
}

impl CameraPose {
    pub fn target_for(angle: PreviewAngle) -> Self {
        match angle {
            PreviewAngle::Iso => Self {
                yaw: 0.56,
                pitch: 0.24,
                zoom: 1.00,
                shell_alpha: 1.00,
                interior_alpha: 0.52,
            },
            PreviewAngle::Front => Self {
                yaw: 0.00,
                pitch: 0.04,
                zoom: 1.08,
                shell_alpha: 1.00,
                interior_alpha: 0.34,
            },
            PreviewAngle::Side => Self {
                yaw: 1.48,
                pitch: 0.06,
                zoom: 1.02,
                shell_alpha: 0.85,
                interior_alpha: 0.70,
            },
            PreviewAngle::Interior => Self {
                yaw: 0.62,
                pitch: 0.20,
                zoom: 1.15,
                shell_alpha: 0.35,
                interior_alpha: 1.00,
            },
        }
    }

    pub fn project(self, v: Vec3, center: Pos2, scale: f32) -> (Pos2, f32) {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();

        let x1 = v.x * cy + v.z * sy;
        let z1 = -v.x * sy + v.z * cy;
        let y2 = v.y * cp - z1 * sp;
        let z2 = v.y * sp + z1 * cp;

        let persp = 3.2 / (3.2 - z2 * 0.65).max(0.8);
        let s = scale * self.zoom * persp;
        (Pos2::new(center.x + x1 * s, center.y - y2 * s), z2)
    }
}

fn c32(rgb: RgbColor, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(rgb.r, rgb.g, rgb.b, alpha)
}

fn mix_white(rgb: RgbColor, amount: f32) -> RgbColor {
    let t = amount.clamp(0.0, 1.0);
    let inv = 1.0 - t;
    RgbColor {
        r: (rgb.r as f32 * inv + 255.0 * t).round() as u8,
        g: (rgb.g as f32 * inv + 255.0 * t).round() as u8,
        b: (rgb.b as f32 * inv + 255.0 * t).round() as u8,
    }
}

fn scale_alpha(alpha: u8, mult: f32) -> u8 {
    ((alpha as f32) * mult.clamp(0.0, 1.0)).round() as u8
}

fn rounded_rect_yz(x: f32, half_z: f32, half_y: f32, radius: f32, segs: usize) -> Vec<Vec3> {
    let r = radius.min(half_z).min(half_y);
    let cz = half_z - r;
    let cy = half_y - r;
    let corners = [
        (cz, cy, 0.0, FRAC_PI_2),
        (-cz, cy, FRAC_PI_2, PI),
        (-cz, -cy, PI, PI + FRAC_PI_2),
        (cz, -cy, PI + FRAC_PI_2, TAU),
    ];
    let mut pts = Vec::with_capacity(corners.len() * (segs + 1));
    for (oc_z, oc_y, a0, a1) in corners {
        for i in 0..=segs {
            let t = i as f32 / segs as f32;
            let a = a0 + (a1 - a0) * t;
            pts.push(Vec3::new(x, oc_y + r * a.sin(), oc_z + r * a.cos()));
        }
    }
    pts
}

fn stadium_xy(z: f32, half_w: f32, half_h: f32, radius: f32, segs: usize) -> Vec<Vec3> {
    let r = radius.min(half_w).min(half_h);
    let cx = half_w - r;
    let cy = half_h - r;
    let corners = [
        (cx, cy, 0.0, FRAC_PI_2),
        (-cx, cy, FRAC_PI_2, PI),
        (-cx, -cy, PI, PI + FRAC_PI_2),
        (cx, -cy, PI + FRAC_PI_2, TAU),
    ];
    let mut pts = Vec::with_capacity(corners.len() * (segs + 1));
    for (oc_x, oc_y, a0, a1) in corners {
        for i in 0..=segs {
            let t = i as f32 / segs as f32;
            let a = a0 + (a1 - a0) * t;
            pts.push(Vec3::new(oc_x + r * a.cos(), oc_y + r * a.sin(), z));
        }
    }
    pts
}

fn circle_xy(cx: f32, cy: f32, z: f32, r: f32, segs: usize) -> Vec<Vec3> {
    (0..segs)
        .map(|i| {
            let a = (i as f32 / segs as f32) * TAU;
            Vec3::new(cx + r * a.cos(), cy + r * a.sin(), z)
        })
        .collect()
}

fn ellipse_yz(x: f32, cz: f32, cy: f32, rz: f32, ry: f32, segs: usize) -> Vec<Vec3> {
    (0..segs)
        .map(|i| {
            let a = (i as f32 / segs as f32) * TAU;
            Vec3::new(x, cy + ry * a.sin(), cz + rz * a.cos())
        })
        .collect()
}

fn project_poly(pts: &[Vec3], cam: CameraPose, center: Pos2, scale: f32) -> Vec<Pos2> {
    pts.iter()
        .map(|&v| cam.project(v, center, scale).0)
        .collect()
}

fn draw_wire_loop(p: &egui::Painter, pts: &[Pos2], width: f32, glow: Color32, core: Color32) {
    if pts.len() < 2 {
        return;
    }
    if glow.a() > 0 {
        p.add(egui::Shape::closed_line(
            pts.to_vec(),
            Stroke::new(width * 2.4, glow),
        ));
    }
    if core.a() > 0 {
        p.add(egui::Shape::closed_line(
            pts.to_vec(),
            Stroke::new(width, core),
        ));
    }
}

#[derive(Clone, Copy)]
struct Viewport3D {
    cam: CameraPose,
    center: Pos2,
    scale: f32,
}

impl Viewport3D {
    fn project(self, v: Vec3) -> Pos2 {
        self.cam.project(v, self.center, self.scale).0
    }
}

#[derive(Clone, Copy)]
struct WireStyle {
    width: f32,
    glow: Color32,
    core: Color32,
}

fn draw_wire_seg(p: &egui::Painter, vp: Viewport3D, a: Vec3, b: Vec3, st: WireStyle) {
    let pa = vp.project(a);
    let pb = vp.project(b);
    if st.glow.a() > 0 {
        p.line_segment([pa, pb], Stroke::new(st.width * 2.3, st.glow));
    }
    if st.core.a() > 0 {
        p.line_segment([pa, pb], Stroke::new(st.width, st.core));
    }
}

fn draw_wire_box(p: &egui::Painter, vp: Viewport3D, min: Vec3, max: Vec3, st: WireStyle) {
    let c000 = Vec3::new(min.x, min.y, min.z);
    let c100 = Vec3::new(max.x, min.y, min.z);
    let c110 = Vec3::new(max.x, max.y, min.z);
    let c010 = Vec3::new(min.x, max.y, min.z);
    let c001 = Vec3::new(min.x, min.y, max.z);
    let c101 = Vec3::new(max.x, min.y, max.z);
    let c111 = Vec3::new(max.x, max.y, max.z);
    let c011 = Vec3::new(min.x, max.y, max.z);

    let edges = [
        (c000, c100),
        (c100, c110),
        (c110, c010),
        (c010, c000),
        (c001, c101),
        (c101, c111),
        (c111, c011),
        (c011, c001),
        (c000, c001),
        (c100, c101),
        (c110, c111),
        (c010, c011),
    ];
    for (a, b) in edges {
        draw_wire_seg(p, vp, a, b, st);
    }
}

fn draw_glow_loop(p: &egui::Painter, pts: &[Pos2], color: RgbColor, width: f32, boost: f32) {
    if pts.len() < 2 {
        return;
    }
    let a1 = scale_alpha(28, boost);
    let a2 = scale_alpha(80, boost);
    let a3 = scale_alpha(245, boost.min(1.0));
    p.add(egui::Shape::closed_line(
        pts.to_vec(),
        Stroke::new(width * 4.2, c32(color, a1)),
    ));
    p.add(egui::Shape::closed_line(
        pts.to_vec(),
        Stroke::new(width * 2.0, c32(color, a2)),
    ));
    p.add(egui::Shape::closed_line(
        pts.to_vec(),
        Stroke::new(width, c32(mix_white(color, 0.35), a3)),
    ));
}

fn draw_glow_seg(p: &egui::Painter, a: Pos2, b: Pos2, color: RgbColor, width: f32, boost: f32) {
    p.line_segment(
        [a, b],
        Stroke::new(width * 3.6, c32(color, scale_alpha(26, boost))),
    );
    p.line_segment(
        [a, b],
        Stroke::new(width * 1.8, c32(color, scale_alpha(76, boost))),
    );
    p.line_segment(
        [a, b],
        Stroke::new(
            width,
            c32(mix_white(color, 0.35), scale_alpha(240, boost.min(1.0))),
        ),
    );
}

fn draw_dashed_line(p: &egui::Painter, a: Pos2, b: Pos2, stroke: Stroke, dash: f32, gap: f32) {
    let delta = b - a;
    let len = delta.length();
    if len <= 1.0 {
        return;
    }
    let dir = delta / len;
    let mut dist = 0.0;
    while dist < len {
        let end = (dist + dash).min(len);
        p.line_segment([a + dir * dist, a + dir * end], stroke);
        dist += dash + gap;
    }
}

fn draw_hud_frame(p: &egui::Painter, rect: Rect) {
    // Ultra-subtle blueprint grid (#FFFFFF08)
    let grid_stroke = Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 8));
    let step = 24.0;
    let mut x = rect.left() + step;
    while x < rect.right() - 4.0 {
        p.line_segment(
            [
                Pos2::new(x, rect.top() + 4.0),
                Pos2::new(x, rect.bottom() - 4.0),
            ],
            grid_stroke,
        );
        x += step;
    }
    let mut y = rect.top() + step;
    while y < rect.bottom() - 4.0 {
        p.line_segment(
            [
                Pos2::new(rect.left() + 4.0, y),
                Pos2::new(rect.right() - 4.0, y),
            ],
            grid_stroke,
        );
        y += step;
    }

    // Faint corner reticle brackets
    let ret = Stroke::new(1.15, Color32::from_rgba_unmultiplied(103, 232, 249, 85));
    let r = rect.shrink(6.0);
    let len = 10.0;
    p.line_segment([r.left_top(), Pos2::new(r.left() + len, r.top())], ret);
    p.line_segment([r.left_top(), Pos2::new(r.left(), r.top() + len)], ret);
    p.line_segment([r.right_top(), Pos2::new(r.right() - len, r.top())], ret);
    p.line_segment([r.right_top(), Pos2::new(r.right(), r.top() + len)], ret);
    p.line_segment(
        [r.left_bottom(), Pos2::new(r.left() + len, r.bottom())],
        ret,
    );
    p.line_segment(
        [r.left_bottom(), Pos2::new(r.left(), r.bottom() - len)],
        ret,
    );
    p.line_segment(
        [r.right_bottom(), Pos2::new(r.right() - len, r.bottom())],
        ret,
    );
    p.line_segment(
        [r.right_bottom(), Pos2::new(r.right(), r.bottom() - len)],
        ret,
    );
}

#[derive(Clone, Copy)]
struct CalloutAnchor {
    zone: usize,
    anchor: Pos2,
    pill_pos: Pos2,
    label: &'static str,
    align_right: bool,
}

fn draw_callouts(
    ui: &mut egui::Ui,
    p: &egui::Painter,
    rect: Rect,
    props: &mut HologramProps<'_>,
    anchors: &[CalloutAnchor],
) {
    let mut hovered_zone: Option<usize> = None;
    let bounds = rect.shrink(6.0);
    for (idx, ca) in anchors.iter().enumerate() {
        let on = props.enabled[ca.zone] && props.colors[ca.zone] != RgbColor::BLACK;
        let zone_rgb = if on {
            props.colors[ca.zone]
        } else {
            RgbColor {
                r: 95,
                g: 118,
                b: 140,
            }
        };
        let is_focused = *props.focused_zone == Some(ca.zone);
        let label_w = p
            .layout_no_wrap(
                ca.label.to_string(),
                egui::FontId::monospace(8.2),
                props.text_primary,
            )
            .size()
            .x;
        let pill_w = (label_w + 22.0).max(96.0);
        let pill_h = 18.0;
        let raw_x = if ca.align_right {
            ca.pill_pos.x - pill_w
        } else {
            ca.pill_pos.x
        };
        let px = raw_x.clamp(bounds.left(), (bounds.right() - pill_w).max(bounds.left()));
        let py = ca
            .pill_pos
            .y
            .clamp(bounds.top(), (bounds.bottom() - pill_h).max(bounds.top()));
        let pill_rect = Rect::from_min_size(Pos2::new(px, py), Vec2::new(pill_w, pill_h));

        let resp = ui.interact(
            pill_rect,
            ui.scope_id().with(("holo_callout", idx)),
            egui::Sense::hover(),
        );
        if resp.hovered() {
            hovered_zone = Some(ca.zone);
        }

        let elbow_x = if ca.align_right {
            pill_rect.left() - 6.0
        } else {
            pill_rect.right() + 6.0
        };
        let elbow = Pos2::new(elbow_x, pill_rect.center().y);
        let edge_pt = Pos2::new(
            if ca.align_right {
                pill_rect.left()
            } else {
                pill_rect.right()
            },
            pill_rect.center().y,
        );

        let leader_col = c32(zone_rgb, if is_focused { 225 } else { 145 });
        let dash_stroke = Stroke::new(if is_focused { 1.35 } else { 1.0 }, leader_col);
        draw_dashed_line(p, ca.anchor, elbow, dash_stroke, 3.0, 2.5);
        p.line_segment([elbow, edge_pt], dash_stroke);

        // Anchor node dot
        p.circle_filled(ca.anchor, 4.5, c32(zone_rgb, 60));
        p.circle_filled(ca.anchor, 2.3, c32(mix_white(zone_rgb, 0.4), 245));

        // Frosted callout pill
        let pill_fill = Color32::from_rgba_unmultiplied(
            props.panel_bg.r(),
            props.panel_bg.g(),
            props.panel_bg.b(),
            215,
        );
        let pill_stroke = if is_focused {
            c32(zone_rgb, 240)
        } else if on {
            c32(zone_rgb, 145)
        } else {
            props.border_col
        };
        p.rect_filled(pill_rect, CornerRadius::same(5), pill_fill);
        p.rect_stroke(
            pill_rect,
            CornerRadius::same(5),
            Stroke::new(if is_focused { 1.25 } else { 1.0 }, pill_stroke),
            StrokeKind::Inside,
        );

        let dot_pos = Pos2::new(pill_rect.left() + 8.0, pill_rect.center().y);
        p.circle_filled(dot_pos, 2.6, c32(zone_rgb, if on { 255 } else { 130 }));
        p.text(
            Pos2::new(pill_rect.left() + 14.0, pill_rect.center().y),
            egui::Align2::LEFT_CENTER,
            ca.label,
            egui::FontId::monospace(8.2),
            if is_focused {
                props.text_primary
            } else {
                props.text_muted
            },
        );
    }
    *props.focused_zone = hovered_zone;
}

/// Renders the pure-Rust 3D Aurora R12 wireframe hologram with smooth 200ms camera pose easing.
pub fn draw_chassis_hologram(ui: &mut egui::Ui, mut props: HologramProps<'_>, height: f32) {
    let desired = Vec2::new(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let p = ui.painter_at(rect);

    // Dark cyan-tinted radial hologram canvas background
    p.rect_filled(
        rect,
        CornerRadius::same(8),
        Color32::from_rgba_unmultiplied(8, 13, 21, 232),
    );
    p.circle_filled(
        rect.center(),
        rect.height() * 0.56,
        Color32::from_rgba_unmultiplied(0, 175, 225, 16),
    );
    draw_hud_frame(&p, rect);

    // Animate camera parameters only during ~200 ms transitions; static frames require 0 repaints.
    let target = CameraPose::target_for(props.angle);
    let cam_id = ui.scope_id().with("r12_holo_cam");
    let anim_t = 0.20;
    let cam = CameraPose {
        yaw: ui
            .ctx()
            .animate_value_with_time(cam_id.with("yaw"), target.yaw, anim_t),
        pitch: ui
            .ctx()
            .animate_value_with_time(cam_id.with("pitch"), target.pitch, anim_t),
        zoom: ui
            .ctx()
            .animate_value_with_time(cam_id.with("zoom"), target.zoom, anim_t),
        shell_alpha: ui.ctx().animate_value_with_time(
            cam_id.with("shell"),
            target.shell_alpha,
            anim_t,
        ),
        interior_alpha: ui.ctx().animate_value_with_time(
            cam_id.with("interior"),
            target.interior_alpha,
            anim_t,
        ),
    };

    let center = rect.center();
    let scale = (height * 0.68).clamp(95.0, 180.0);

    // Base cyan hologram wire colors
    let sa = cam.shell_alpha;
    let ia = cam.interior_alpha;
    let shell_fill = Color32::from_rgba_unmultiplied(0, 216, 255, scale_alpha(13, sa));
    let shell_glow = Color32::from_rgba_unmultiplied(56, 189, 248, scale_alpha(48, sa));
    let shell_core = Color32::from_rgba_unmultiplied(103, 232, 249, scale_alpha(178, sa));

    let int_fill = Color32::from_rgba_unmultiplied(0, 216, 255, scale_alpha(14, ia));
    let int_glow = Color32::from_rgba_unmultiplied(56, 189, 248, scale_alpha(40, ia));
    let int_core = Color32::from_rgba_unmultiplied(125, 211, 252, scale_alpha(168, ia));

    let vp = Viewport3D { cam, center, scale };
    let int_st = WireStyle {
        width: 0.9,
        glow: int_glow,
        core: int_core,
    };
    let shell_st = WireStyle {
        width: 0.9,
        glow: shell_glow,
        core: shell_core,
    };

    // --- Layer 1: Interior Hardware Skeleton (PSU Shroud, Mobo/I/O, GPU Bracket, Fan Rings) ---
    // PSU Shroud (lower bay)
    let psu_min = Vec3::new(-0.185, -0.50, -0.44);
    let psu_max = Vec3::new(0.185, -0.25, 0.16);
    let psu_face = [
        vp.project(Vec3::new(-0.185, -0.50, -0.44)),
        vp.project(Vec3::new(-0.185, -0.25, -0.44)),
        vp.project(Vec3::new(-0.185, -0.25, 0.16)),
        vp.project(Vec3::new(-0.185, -0.50, 0.16)),
    ];
    p.add(egui::Shape::convex_polygon(
        psu_face.to_vec(),
        int_fill,
        Stroke::NONE,
    ));
    draw_wire_box(&p, vp, psu_min, psu_max, int_st);

    // Motherboard Tray & Rear I/O Frame
    draw_wire_box(
        &p,
        vp,
        Vec3::new(-0.17, -0.22, -0.45),
        Vec3::new(-0.08, 0.43, -0.02),
        WireStyle {
            width: 0.8,
            ..int_st
        },
    );
    // CPU pump block circle
    let cpu_ring = circle_xy(-0.06, 0.22, -0.22, 0.07, 16);
    draw_wire_loop(
        &p,
        &project_poly(&cpu_ring, cam, center, scale),
        0.85,
        int_glow,
        int_core,
    );

    // GPU Card & Bracket Outline
    draw_wire_box(
        &p,
        vp,
        Vec3::new(-0.16, -0.04, -0.42),
        Vec3::new(0.13, 0.07, 0.25),
        WireStyle {
            width: 1.0,
            ..int_st
        },
    );
    // Front GPU support arm
    draw_wire_seg(
        &p,
        vp,
        Vec3::new(0.08, -0.25, 0.16),
        Vec3::new(0.08, -0.04, 0.22),
        WireStyle {
            width: 0.85,
            ..int_st
        },
    );

    // Interior Rear Fan Shroud + Front Intake Fan Ring
    for (fz, fy, fr) in [(-0.44, 0.24, 0.13), (0.33, -0.18, 0.135)] {
        let outer = circle_xy(0.0, fy, fz, fr, 20);
        let hub = circle_xy(0.0, fy, fz, fr * 0.28, 12);
        draw_wire_loop(
            &p,
            &project_poly(&outer, cam, center, scale),
            0.9,
            int_glow,
            int_core,
        );
        draw_wire_loop(
            &p,
            &project_poly(&hub, cam, center, scale),
            0.75,
            Color32::TRANSPARENT,
            int_core,
        );
    }

    // --- Layer 2: Outer Aurora R12 Tower Shell ---
    let left_profile = rounded_rect_yz(-0.26, 0.50, 0.56, 0.19, 4);
    let right_profile = rounded_rect_yz(0.26, 0.50, 0.56, 0.19, 4);
    let left_2d = project_poly(&left_profile, cam, center, scale);
    let right_2d = project_poly(&right_profile, cam, center, scale);

    // Subtle translucent cyan-slate side fill
    p.add(egui::Shape::convex_polygon(
        left_2d.clone(),
        shell_fill,
        Stroke::NONE,
    ));

    // Draw far side first, cross-ribs, then near side
    draw_wire_loop(&p, &right_2d, 0.9, shell_glow, shell_core);
    for (idx, (&lv, &rv)) in left_profile.iter().zip(right_profile.iter()).enumerate() {
        // Connect key chamfer ribs cleanly without cluttering every segment
        if idx % 3 == 0 {
            draw_wire_seg(
                &p,
                vp,
                lv,
                rv,
                WireStyle {
                    width: 0.85,
                    ..shell_st
                },
            );
        }
    }
    draw_wire_loop(&p, &left_2d, 1.15, shell_glow, shell_core);

    // --- Layer 3: Top Roof Louvers & Rear Exhaust Grilles ---
    // Top roof horizontal louvers
    for i in 0..6 {
        let z = -0.24 + (i as f32) * 0.088;
        draw_wire_seg(
            &p,
            vp,
            Vec3::new(-0.18, 0.556, z),
            Vec3::new(0.18, 0.556, z),
            shell_st,
        );
    }

    // Side panel rear exhaust vents (upper circular grille + lower PSU pill grille)
    let side_upper_vent = ellipse_yz(-0.262, -0.29, 0.24, 0.125, 0.135, 18);
    let side_upper_inner = ellipse_yz(-0.262, -0.29, 0.24, 0.065, 0.070, 14);
    draw_wire_loop(
        &p,
        &project_poly(&side_upper_vent, cam, center, scale),
        0.9,
        shell_glow,
        shell_core,
    );
    draw_wire_loop(
        &p,
        &project_poly(&side_upper_inner, cam, center, scale),
        0.75,
        Color32::TRANSPARENT,
        shell_core,
    );

    let side_lower_vent = ellipse_yz(-0.262, -0.29, -0.35, 0.115, 0.065, 16);
    draw_wire_loop(
        &p,
        &project_poly(&side_lower_vent, cam, center, scale),
        0.85,
        shell_glow,
        shell_core,
    );
    for slot in [-0.37, -0.35, -0.33] {
        draw_wire_seg(
            &p,
            vp,
            Vec3::new(-0.262, slot, -0.37),
            Vec3::new(-0.262, slot, -0.21),
            WireStyle {
                width: 0.7,
                glow: Color32::TRANSPARENT,
                core: shell_core,
            },
        );
    }

    // Rear panel exhaust grille frame (-Z)
    let rear_fan = circle_xy(0.0, 0.24, -0.498, 0.145, 18);
    draw_wire_loop(
        &p,
        &project_poly(&rear_fan, cam, center, scale),
        0.85,
        shell_glow,
        shell_core,
    );

    // --- Layer 4: Front Oval Bezel, Center Spine & Front I/O Port Ticks ---
    let outer_bezel = stadium_xy(0.498, 0.185, 0.445, 0.175, 5);
    let inner_intake = stadium_xy(0.476, 0.125, 0.375, 0.115, 5);
    let outer_bezel_2d = project_poly(&outer_bezel, cam, center, scale);
    let inner_intake_2d = project_poly(&inner_intake, cam, center, scale);

    p.add(egui::Shape::convex_polygon(
        inner_intake_2d.clone(),
        Color32::from_rgba_unmultiplied(4, 14, 24, scale_alpha(150, sa)),
        Stroke::NONE,
    ));
    draw_wire_loop(&p, &outer_bezel_2d, 1.05, shell_glow, shell_core);
    draw_wire_loop(&p, &inner_intake_2d, 0.9, shell_glow, shell_core);

    // Vertical center spine
    draw_wire_seg(
        &p,
        vp,
        Vec3::new(0.0, -0.365, 0.495),
        Vec3::new(0.0, 0.395, 0.495),
        WireStyle {
            width: 1.1,
            ..shell_st
        },
    );
    // Front I/O USB / audio port ticks along spine
    for iy in [0.16, 0.11, 0.06, 0.01] {
        let tick = stadium_xy(0.501, 0.014, 0.011, 0.005, 3);
        let shifted: Vec<Vec3> = tick
            .into_iter()
            .map(|v| Vec3::new(v.x, v.y + iy, v.z))
            .collect();
        draw_wire_loop(
            &p,
            &project_poly(&shifted, cam, center, scale),
            0.85,
            Color32::TRANSPARENT,
            shell_core,
        );
    }

    // --- Layer 5: Live RGB Zone Illumination ---
    let mut anchors: Vec<CalloutAnchor> = Vec::new();
    let boost_for = |z: usize| -> f32 {
        if *props.focused_zone == Some(z) {
            1.35
        } else {
            1.0
        }
    };

    // Zone 2: Front Mesh Ring (4-zone hardware only)
    if props.zone_limit >= 3 {
        let z2_on = props.enabled[2] && props.colors[2] != RgbColor::BLACK;
        let z2_col = props.colors[2];
        if z2_on {
            let mesh_loop = stadium_xy(0.491, 0.180, 0.440, 0.170, 5);
            draw_glow_loop(
                &p,
                &project_poly(&mesh_loop, cam, center, scale),
                z2_col,
                1.35,
                boost_for(2),
            );
            for mx in [-0.07, 0.07] {
                let pa = cam.project(Vec3::new(mx, -0.34, 0.482), center, scale).0;
                let pb = cam.project(Vec3::new(mx, 0.34, 0.482), center, scale).0;
                draw_glow_seg(&p, pa, pb, z2_col, 0.85, boost_for(2) * 0.7);
            }
        }
        let z2_anchor = cam.project(Vec3::new(0.145, -0.25, 0.492), center, scale).0;
        anchors.push(CalloutAnchor {
            zone: 2,
            anchor: z2_anchor,
            pill_pos: Pos2::new(rect.right() - 8.0, rect.bottom() - 30.0),
            label: "ZONE 2: FRONT MESH",
            align_right: true,
        });
    }

    // Zone 1: Front Ring (Concentric stadium/oval loop)
    let z1_on = props.enabled[1] && props.colors[1] != RgbColor::BLACK;
    let z1_col = props.colors[1];
    let z1_ring = stadium_xy(0.503, 0.153, 0.410, 0.143, 6);
    let z1_ring_2d = project_poly(&z1_ring, cam, center, scale);
    if z1_on {
        draw_glow_loop(&p, &z1_ring_2d, z1_col, 1.85, boost_for(1));
    } else {
        draw_wire_loop(
            &p,
            &z1_ring_2d,
            1.1,
            Color32::TRANSPARENT,
            Color32::from_rgba_unmultiplied(103, 232, 249, 95),
        );
    }
    let z1_anchor = cam.project(Vec3::new(0.150, 0.25, 0.503), center, scale).0;
    anchors.push(CalloutAnchor {
        zone: 1,
        anchor: z1_anchor,
        pill_pos: Pos2::new(rect.right() - 8.0, rect.top() + 26.0),
        label: "ZONE 1: FRONT RING",
        align_right: true,
    });

    // Zone 0: Power Button (Alien head oval on upper front spine)
    let z0_on = props.enabled[0] && props.colors[0] != RgbColor::BLACK;
    let z0_col = props.colors[0];
    let pwr_pts: Vec<Vec3> = (0..14)
        .map(|i| {
            let a = (i as f32 / 14.0) * TAU;
            Vec3::new(0.036 * a.cos(), 0.285 + 0.048 * a.sin(), 0.504)
        })
        .collect();
    let pwr_2d = project_poly(&pwr_pts, cam, center, scale);
    if z0_on {
        p.add(egui::Shape::convex_polygon(
            pwr_2d.clone(),
            c32(z0_col, 55),
            Stroke::NONE,
        ));
        draw_glow_loop(&p, &pwr_2d, z0_col, 1.4, boost_for(0));
        // Tiny alien eyes inside power oval
        let le = cam
            .project(Vec3::new(-0.013, 0.289, 0.505), center, scale)
            .0;
        let re = cam.project(Vec3::new(0.013, 0.289, 0.505), center, scale).0;
        p.circle_filled(le, 1.4, c32(mix_white(z0_col, 0.7), 245));
        p.circle_filled(re, 1.4, c32(mix_white(z0_col, 0.7), 245));
    } else {
        draw_wire_loop(
            &p,
            &pwr_2d,
            1.0,
            Color32::TRANSPARENT,
            Color32::from_rgba_unmultiplied(103, 232, 249, 120),
        );
    }
    let z0_anchor = cam
        .project(Vec3::new(-0.010, 0.285, 0.504), center, scale)
        .0;
    anchors.push(CalloutAnchor {
        zone: 0,
        anchor: z0_anchor,
        pill_pos: Pos2::new(rect.left() + 8.0, rect.top() + 26.0),
        label: "ZONE 0: POWER",
        align_right: false,
    });

    // Zone 3: Side ALIENWARE Logo (4-zone hardware only)
    if props.zone_limit >= 3 {
        let z3_on = props.enabled[3] && props.colors[3] != RgbColor::BLACK;
        let z3_col = props.colors[3];
        let side_col = if z3_on {
            c32(mix_white(z3_col, 0.25), 240)
        } else {
            Color32::from_rgba_unmultiplied(103, 232, 249, 85)
        };
        let letters = ["A", "L", "I", "E", "N", "W", "A", "R", "E"];
        for (i, ch) in letters.iter().enumerate() {
            let y = 0.26 - (i as f32) * 0.062;
            let lpos = cam.project(Vec3::new(-0.264, y, 0.04), center, scale).0;
            if z3_on {
                p.circle_filled(
                    lpos,
                    3.6 * cam.zoom,
                    c32(z3_col, scale_alpha(38, boost_for(3))),
                );
            }
            p.text(
                lpos,
                egui::Align2::CENTER_CENTER,
                *ch,
                egui::FontId::monospace((6.8 * cam.zoom).max(5.5)),
                side_col,
            );
        }
        let z3_anchor = cam.project(Vec3::new(-0.264, -0.02, 0.04), center, scale).0;
        anchors.push(CalloutAnchor {
            zone: 3,
            anchor: z3_anchor,
            pill_pos: Pos2::new(rect.left() + 8.0, rect.bottom() - 30.0),
            label: "ZONE 3: SIDE LOGO",
            align_right: false,
        });
    }

    draw_callouts(ui, &p, rect, &mut props, &anchors);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_poses_produce_distinct_projections() {
        let iso = CameraPose::target_for(PreviewAngle::Iso);
        let front = CameraPose::target_for(PreviewAngle::Front);
        let side = CameraPose::target_for(PreviewAngle::Side);
        let interior = CameraPose::target_for(PreviewAngle::Interior);

        let pt = Vec3::new(0.0, 0.0, 0.5);
        let center = Pos2::new(170.0, 100.0);
        let p_front = front.project(pt, center, 130.0).0;
        let p_iso = iso.project(pt, center, 130.0).0;
        let p_side = side.project(pt, center, 130.0).0;

        assert!((p_front.x - center.x).abs() < 0.01);
        assert!(p_iso.x > p_front.x);
        assert!(p_side.x > p_iso.x);
        assert!(interior.shell_alpha < iso.shell_alpha);
        assert!(interior.interior_alpha > iso.interior_alpha);
    }
}
