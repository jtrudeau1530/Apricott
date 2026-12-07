use crate::cable::physics::{CableMode, CableTweaks};
use crate::state::AppState;

// labelled slider with a tooltip
fn tweakable(
    ui: &mut egui::Ui,
    label: &str,
    tooltip: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    step: Option<f64>,
) -> bool {
    let label_resp = ui.label(
        egui::RichText::new(label)
            .size(11.0)
            .color(egui::Color32::from_gray(160)),
    );
    label_resp.on_hover_text(tooltip);

    let mut slider = egui::Slider::new(value, range);
    if let Some(s) = step {
        slider = slider.step_by(s);
    }
    let changed = ui.add(slider).changed();
    ui.add_space(4.0);
    changed
}

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    if !state.cable_tweaks_open {
        return;
    }

    let mut open = true;
    let mut changed = false;

    egui::Window::new("Cable Tweaks").order(egui::Order::Foreground)
        .open(&mut open)
        .resizable(false)
        .collapsible(true)
        .default_pos([200.0, 100.0])
        .fixed_size([300.0, 600.0])
        .frame(
            egui::Frame::window(&ctx.style())
                .fill(egui::Color32::from_rgba_unmultiplied(24, 26, 30, 240))
                .inner_margin(egui::Margin::same(12))
                .corner_radius(egui::CornerRadius::same(8)),
        )
        .show(ctx, |ui| {
            let t = &mut state.cable_tweaks;

            // mode toggle
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Cable Mode")
                        .size(12.0)
                        .strong()
                        .color(egui::Color32::from_gray(200)),
                );
                let is_physics = t.mode == CableMode::Physics;
                if ui.selectable_label(is_physics, "Physics").clicked() && !is_physics {
                    t.mode = CableMode::Physics;
                    // physics needs a reset when switching back
                    state
                        .cable_physics
                        .values_mut()
                        .for_each(|p| p.initialized = false);
                    changed = true;
                }
                let is_bezier = t.mode == CableMode::Bezier;
                if ui.selectable_label(is_bezier, "Bezier").clicked() && !is_bezier {
                    t.mode = CableMode::Bezier;
                    changed = true;
                }
            });

            ui.add_space(4.0);
            ui.separator();
            ui.add_space(4.0);

            // physics sliders only in physics mode
            if t.mode == CableMode::Physics {
                // cable stats
                let cable_count = state.cables.len();
                if cable_count > 0 {
                    ui.label(
                        egui::RichText::new(format!("Active Cables: {cable_count}"))
                            .size(12.0)
                            .strong()
                            .color(egui::Color32::from_gray(200)),
                    );

                    let mut min_len = f32::MAX;
                    let mut max_len = 0.0_f32;
                    let mut total_len = 0.0_f32;
                    let mut count = 0u32;

                    for phys in state.cable_physics.values() {
                        if !phys.initialized || phys.nodes.len() < 2 {
                            continue;
                        }
                        let mut cable_len = 0.0_f32;
                        for i in 0..phys.nodes.len() - 1 {
                            cable_len += (phys.nodes[i + 1] - phys.nodes[i]).length();
                        }
                        min_len = min_len.min(cable_len);
                        max_len = max_len.max(cable_len);
                        total_len += cable_len;
                        count += 1;
                    }

                    if count > 0 {
                        let avg_len = total_len / count as f32;
                        let seg_count = t.segment_count as f32;

                        ui.label(
                            egui::RichText::new(format!(
                                "Length  min: {:.0}  avg: {:.0}  max: {:.0} px",
                                min_len, avg_len, max_len
                            ))
                            .size(10.0)
                            .color(egui::Color32::from_gray(140)),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "Seg/Length  min: {:.2}  avg: {:.2}  max: {:.2}",
                                seg_count / max_len,
                                seg_count / avg_len,
                                seg_count / min_len,
                            ))
                            .size(10.0)
                            .color(egui::Color32::from_gray(140)),
                        )
                        .on_hover_text(
                            "Segments per pixel. Higher = smoother curve, lower = faster.\n\
                             Adjust Segment Count or Base Rest Length to change this ratio.",
                        );
                    }

                    ui.add_space(4.0);
                    ui.separator();
                    ui.add_space(4.0);
                }

                // sliders
                let mut seg = t.segment_count as f32;
                if tweakable(
                    ui,
                    "Segment Count",
                    "Number of points in each cable chain.\n\
                     More = smoother curve but heavier to simulate.\n\
                     10-12 for snappy, 40+ for very smooth drape.",
                    &mut seg,
                    4.0..=80.0,
                    Some(1.0),
                ) {
                    t.segment_count = seg as usize;
                    state
                        .cable_physics
                        .values_mut()
                        .for_each(|p| p.initialized = false);
                    changed = true;
                }

                if tweakable(
                    ui,
                    "Gravity",
                    "Downward pull on cable nodes.\n\
                     Lower = floaty/light, higher = heavy droop.\n\
                     200 for light, 800 for heavy.",
                    &mut t.gravity,
                    0.0..=2000.0,
                    None,
                ) {
                    changed = true;
                }

                if tweakable(
                    ui,
                    "Damping",
                    "Velocity damping per frame.\n\
                     Lower = cables settle faster, feel stiffer.\n\
                     Higher = cables swing/bounce longer.\n\
                     0.85 = stiff, 0.97 = bouncy.",
                    &mut t.damping,
                    0.0..=1.0,
                    None,
                ) {
                    changed = true;
                }

                let mut iters = t.constraint_iterations as f32;
                if tweakable(
                    ui,
                    "Constraint Iterations",
                    "How many times per frame distance constraints are enforced.\n\
                     More = stiffer, more rigid cable.\n\
                     Fewer = stretchier, more elastic.",
                    &mut iters,
                    1.0..=30.0,
                    Some(1.0),
                ) {
                    t.constraint_iterations = iters as usize;
                    changed = true;
                }

                if tweakable(
                    ui,
                    "Bend Stiffness",
                    "Resistance to bending along the cable middle.\n\
                     0 = fully floppy, 1 = perfectly straight.\n\
                     0.03 for loose, 0.2-0.3 for stiff.",
                    &mut t.bend_stiffness,
                    0.0..=1.0,
                    None,
                ) {
                    changed = true;
                }

                if tweakable(
                    ui,
                    "Tail Stiffness",
                    "Stiffness near the cable endpoints (jacks).\n\
                     Makes cables exit connectors relatively straight.\n\
                     Higher = more rigid near the plugs.",
                    &mut t.tail_stiffness,
                    0.0..=1.0,
                    None,
                ) {
                    changed = true;
                }

                let mut tail_seg = t.tail_segments as f32;
                if tweakable(
                    ui,
                    "Tail Segments",
                    "How many segments from each end get tail stiffness.\n\
                     Higher = longer rigid section near jacks.",
                    &mut tail_seg,
                    0.0..=20.0,
                    Some(1.0),
                ) {
                    t.tail_segments = tail_seg as usize;
                    changed = true;
                }

                if tweakable(
                    ui,
                    "Slack Factor",
                    "Cable rest length multiplier vs straight-line distance.\n\
                     1.0 = taut, 1.15 = slight sag, 1.5 = very loose.\n\
                     Guarantees visible droop.",
                    &mut t.slack_factor,
                    1.0..=2.0,
                    None,
                ) {
                    changed = true;
                }

                if tweakable(
                    ui,
                    "Base Segment Rest Length",
                    "Base rest length per segment in pixels (before scale).\n\
                     Controls minimum total cable length.\n\
                     Higher = longer cables even for short distances.",
                    &mut t.base_segment_rest_len,
                    1.0..=100.0,
                    None,
                ) {
                    changed = true;
                }

                if tweakable(
                    ui,
                    "Rest Offset Adapt Rate",
                    "How fast cables 'remember' their resting shape.\n\
                     Higher = cables settle into position faster.\n\
                     0 = no memory, cables always return to default shape.",
                    &mut t.rest_offset_adapt_rate,
                    0.0..=2.0,
                    None,
                ) {
                    changed = true;
                }

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(4.0);

                // segments per length
                ui.label(
                    egui::RichText::new("Segments / 100px")
                        .size(11.0)
                        .color(egui::Color32::from_gray(160)),
                )
                .on_hover_text(
                    "Target segment density per 100px of cable length.\n\
                     Adjusts Segment Count based on the average cable length.\n\
                     Higher = smoother but heavier, lower = faster but chunkier.",
                );

                let avg_cable_len = {
                    let mut total = 0.0_f32;
                    let mut cnt = 0u32;
                    for phys in state.cable_physics.values() {
                        if !phys.initialized || phys.nodes.len() < 2 {
                            continue;
                        }
                        let mut l = 0.0_f32;
                        for i in 0..phys.nodes.len() - 1 {
                            l += (phys.nodes[i + 1] - phys.nodes[i]).length();
                        }
                        total += l;
                        cnt += 1;
                    }
                    if cnt > 0 {
                        total / cnt as f32
                    } else {
                        300.0
                    }
                };

                let current_ratio = t.segment_count as f32 / (avg_cable_len / 100.0).max(0.01);
                let mut ratio = current_ratio;
                if ui
                    .add(egui::Slider::new(&mut ratio, 1.0..=50.0).text("seg/100px"))
                    .changed()
                {
                    let new_seg = ((ratio * avg_cable_len / 100.0).round() as usize).clamp(4, 80);
                    if new_seg != t.segment_count {
                        t.segment_count = new_seg;
                        state
                            .cable_physics
                            .values_mut()
                            .for_each(|p| p.initialized = false);
                        changed = true;
                    }
                }
            }

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(4.0);

            ui.horizontal(|ui| {
                if ui.button("Reset Defaults").clicked() {
                    let new_defaults = CableTweaks::default();
                    let old_seg_count = state.cable_tweaks.segment_count;
                    state.cable_tweaks = new_defaults;
                    if state.cable_tweaks.segment_count != old_seg_count {
                        state
                            .cable_physics
                            .values_mut()
                            .for_each(|p| p.initialized = false);
                    }
                    changed = true;
                }
                if ui.button("Print to Console").clicked() {
                    let t = &state.cable_tweaks;
                    println!("--- Cable Tweaks ---");
                    println!("mode: {:?}", t.mode);
                    println!("segment_count: {}", t.segment_count);
                    println!("gravity: {:.1}", t.gravity);
                    println!("damping: {:.3}", t.damping);
                    println!("constraint_iterations: {}", t.constraint_iterations);
                    println!("bend_stiffness: {:.3}", t.bend_stiffness);
                    println!("tail_stiffness: {:.3}", t.tail_stiffness);
                    println!("tail_segments: {}", t.tail_segments);
                    println!("slack_factor: {:.3}", t.slack_factor);
                    println!("base_segment_rest_len: {:.1}", t.base_segment_rest_len);
                    println!("rest_offset_adapt_rate: {:.3}", t.rest_offset_adapt_rate);
                    println!("--------------------");
                }
            });
        });

    if !open {
        state.cable_tweaks_open = false;
    }

    // autosave on any change
    if changed {
        state.cable_tweaks.save();
    }
}
