//! Slide-in catalog of modules and decor. Drag a tile onto the canvas.

use crate::art;
use crate::decor::{DecorDrag, DecorItem, DecorTool, CATALOG_ITEMS};
use crate::registry;
use crate::state::{AppState, DragState};
use crate::theme;
use crate::ui::decor_ui;

// sidebar row, module or decor category
#[derive(Clone, Copy, PartialEq)]
enum Section {
    Modules(&'static str),
    Decor(&'static str),
}

// decor tile, an item or the area draw tool
#[derive(Clone, Copy)]
enum DecorEntry {
    Item(DecorItem),
    Draw(DecorTool),
}

pub fn draw(ctx: &egui::Context, state: &mut AppState) {
    // slide animation
    let target = if state.catalog_open { 1.0_f32 } else { 0.0 };
    let speed = 8.0;
    state.catalog_anim_t += (target - state.catalog_anim_t) * (speed * state.frame_dt).min(1.0);

    if (state.catalog_anim_t - target).abs() < 0.001 {
        state.catalog_anim_t = target;
    }

    // search starts empty next time
    if !state.catalog_open {
        state.catalog_search.clear();
    }
    if state.catalog_anim_t <= 0.0 {
        return;
    }

    let screen = ctx.screen_rect();
    let panel_width = screen.width() * 0.25;

    // smooth-step
    let t = state.catalog_anim_t;
    let eased = t * t * (3.0 - 2.0 * t);

    // t = 0 is off-screen right, t = 1 fully in
    let x_offset = panel_width * (1.0 - eased);

    let mut grabbed = false;
    let mut chosen: Option<DecorEntry> = None;

    egui::Area::new(egui::Id::new("catalog_panel"))
        .fixed_pos(egui::pos2(screen.max.x - panel_width + x_offset, screen.min.y))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            let panel_rect = egui::Rect::from_min_size(
                egui::pos2(screen.max.x - panel_width + x_offset, screen.min.y),
                egui::vec2(panel_width, screen.height()),
            );

            ui.painter().rect_filled(
                panel_rect,
                0.0,
                // opaque, or the toolbar button shows through the header
                egui::Color32::from_rgb(20, 22, 26),
            );
            ui.painter().line_segment(
                [panel_rect.left_top(), panel_rect.left_bottom()],
                egui::Stroke::new(1.0, egui::Color32::from_gray(50)),
            );

            ui.allocate_rect(panel_rect, egui::Sense::hover());

            let inner_rect = panel_rect.shrink(12.0);
            let mut child_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner_rect)
                    .layout(egui::Layout::top_down(egui::Align::LEFT)),
            );

            // header
            child_ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Catalog")
                        .size(18.0)
                        .strong()
                        .color(egui::Color32::from_gray(220)),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                // U+2715 isn't in the bundled fonts and draws as an empty box
                                egui::RichText::new("\u{2716}").size(16.0),
                            )
                            .frame(false),
                        )
                        .clicked()
                    {
                        state.catalog_open = false;
                    }
                });
            });

            child_ui.add_space(8.0);

            // search
            child_ui.horizontal(|ui| {
                let search_response = ui.add(
                    egui::TextEdit::singleline(&mut state.catalog_search)
                        .desired_width(ui.available_width())
                        .hint_text("Search...")
                        .font(egui::TextStyle::Body),
                );
                if state.catalog_open && state.catalog_search.is_empty() {
                    search_response.request_focus();
                }
            });

            child_ui.add_space(8.0);
            child_ui.separator();
            child_ui.add_space(8.0);

            // search filters every category, the sidebar shows match counts
            let search_lower = state.catalog_search.to_lowercase();
            let all = registry::all_module_types();
            let category_of = |m: &apricott_common::module::ModuleType| -> &'static str {
                CATEGORIES.iter().chain(&MOD_CATEGORIES).copied().find(|c| *c == m.category).unwrap_or("Other")
            };
            let mut sections: Vec<Section> = CATEGORIES.iter().map(|c| Section::Modules(c)).collect();
            // these only when something is in them
            for c in MOD_CATEGORIES.iter().copied().chain(["Other"]) {
                if all.iter().any(|m| category_of(m) == c) {
                    sections.push(Section::Modules(c));
                }
            }
            let first_decor = sections.len();
            sections.extend(DECOR_CATEGORIES.iter().map(|c| Section::Decor(c)));
            let matches = |m: &apricott_common::module::ModuleType| {
                search_lower.is_empty()
                    || m.title().to_lowercase().contains(&search_lower)
                    || m.description.to_lowercase().contains(&search_lower)
            };
            let decor_matches = |e: &DecorEntry| {
                let (name, desc) = decor_text(*e);
                search_lower.is_empty() || name.to_lowercase().contains(&search_lower) || desc.to_lowercase().contains(&search_lower)
            };
            let counts: Vec<usize> = sections
                .iter()
                .map(|sec| match sec {
                    Section::Modules(c) => all.iter().filter(|m| category_of(m) == *c && matches(m)).count(),
                    Section::Decor(c) => decor_in(c).iter().filter(|e| decor_matches(e)).count(),
                })
                .collect();
            let mut sel = state.catalog_category.min(sections.len() - 1);
            // jump to a category with matches
            if counts[sel] == 0 {
                if let Some(k) = counts.iter().position(|c| *c > 0) {
                    sel = k;
                }
            }

            let body = child_ui.available_rect_before_wrap();
            let side_w = (body.width() * 0.3).clamp(110.0, 140.0);
            let side = egui::Rect::from_min_size(body.min, egui::vec2(side_w, body.height()));
            let grid = egui::Rect::from_min_max(egui::pos2(side.max.x + 10.0, body.min.y), body.max);
            child_ui.painter().line_segment(
                [egui::pos2(side.max.x + 4.0, body.min.y), egui::pos2(side.max.x + 4.0, body.max.y)],
                egui::Stroke::new(1.0_f32, egui::Color32::from_gray(50)),
            );

            // sidebar, separator between modules and decor
            let mut side_ui = child_ui.new_child(egui::UiBuilder::new().max_rect(side).layout(egui::Layout::top_down(egui::Align::LEFT)));
            for (k, sec) in sections.iter().enumerate() {
                if k == first_decor {
                    side_ui.add_space(4.0);
                    let (r, _) = side_ui.allocate_exact_size(egui::vec2(side_w, 9.0), egui::Sense::hover());
                    side_ui.painter().line_segment(
                        [egui::pos2(r.min.x + 8.0, r.center().y), egui::pos2(r.max.x - 8.0, r.center().y)],
                        egui::Stroke::new(1.0_f32, egui::Color32::from_gray(60)),
                    );
                    side_ui.add_space(4.0);
                }
                let (r, resp) = side_ui.allocate_exact_size(egui::vec2(side_w, 30.0), egui::Sense::click());
                let chosen_row = k == sel;
                if chosen_row {
                    art::draw9(side_ui.painter(), "catalog/category-selected", r, 1.0, [6.0, 5.0, 5.0, 5.0], egui::Color32::WHITE);
                } else if resp.hovered() {
                    art::draw9(side_ui.painter(), "catalog/category-hover", r, 1.0, [5.0; 4], egui::Color32::WHITE);
                }
                let col = if chosen_row {
                    egui::Color32::from_gray(235)
                } else if counts[k] == 0 {
                    egui::Color32::from_gray(90)
                } else {
                    egui::Color32::from_gray(185)
                };
                let name = match sec {
                    Section::Modules(c) => short_name(c),
                    Section::Decor(c) => c,
                };
                side_ui.painter().text(r.left_center() + egui::vec2(12.0, 0.0), egui::Align2::LEFT_CENTER, name, egui::FontId::proportional(13.0), col);
                side_ui.painter().text(r.right_center() - egui::vec2(8.0, 0.0), egui::Align2::RIGHT_CENTER, counts[k].to_string(), egui::FontId::proportional(11.0), egui::Color32::from_gray(110));
                if resp.clicked() {
                    sel = k;
                    state.catalog_category = k;
                    crate::state::save_catalog_category(k);
                }
                side_ui.add_space(2.0);
            }

            // tiles
            let mut grid_ui = child_ui.new_child(egui::UiBuilder::new().max_rect(grid).layout(egui::Layout::top_down(egui::Align::LEFT)));
            match sections[sel] {
                Section::Modules(cat) => {
                    let mut in_section: Vec<apricott_common::module::ModuleType> =
                        all.iter().filter(|m| category_of(m) == cat && matches(m)).cloned().collect();
                    in_section.sort_by(|a, b| (a.size[0], a.title()).cmp(&(b.size[0], b.title())));
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut grid_ui, |ui| {
                        if in_section.is_empty() {
                            ui.add_space(20.0);
                            ui.label(egui::RichText::new("Nothing found").size(14.0).color(egui::Color32::from_gray(120)));
                            return;
                        }
                        // fixed scale, big boards shrink to fit the width
                        let avail = ui.available_width();
                        let k = (avail / 2.0 - 10.0).min(110.0) / theme::MODULE_BASE_WIDTH;
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(10.0, 14.0);
                            for module_type in &in_section {
                                let kk = k.min(avail / module_type.size[0] as f32);
                                let size = egui::vec2(module_type.size[0] as f32 * kk, module_type.size[1] as f32 * kk);
                                if entry(ui, state, module_type, size) {
                                    grabbed = true;
                                }
                            }
                        });
                    });
                }
                Section::Decor(cat) => {
                    let shown: Vec<DecorEntry> = decor_in(cat).into_iter().filter(|e| decor_matches(e)).collect();
                    egui::ScrollArea::vertical().auto_shrink([false, false]).show(&mut grid_ui, |ui| {
                        if shown.is_empty() {
                            ui.add_space(20.0);
                            ui.label(egui::RichText::new("Nothing found").size(14.0).color(egui::Color32::from_gray(120)));
                            return;
                        }
                        let tile_w = ((ui.available_width() - 10.0) / 2.0).floor().min(130.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(10.0, 14.0);
                            for e in &shown {
                                if let Some(c) = decor_tile(ui, *e, tile_w) {
                                    chosen = Some(c);
                                }
                            }
                        });
                    });
                }
            }
        });

    match chosen {
        Some(DecorEntry::Item(item)) => {
            state.decor.tool = None;
            state.decor.drag = Some(DecorDrag::Place { item, vertical: false });
            grabbed = true;
        }
        Some(DecorEntry::Draw(tool)) => {
            state.decor.tool = Some(tool);
            grabbed = true;
        }
        None => {}
    }
    if grabbed {
        state.catalog_open = false;
    }
}

// sidebar label
fn short_name(section: &str) -> &str {
    match section {
        "Inputs / Sources" => "Sources",
        "External Connections" => "External",
        "Players / Recorders" => "Play / Record",
        s => s,
    }
}

const CATEGORIES: [&str; 6] = ["Inputs / Sources", "Outputs", "Processing", "Switches", "Control", "External Connections"];
// sections mods can use besides the ones above
const MOD_CATEGORIES: [&str; 2] = ["Generators", "Players / Recorders"];

// one entry tile, true when a drag starts
fn entry(ui: &mut egui::Ui, state: &mut AppState, module_type: &apricott_common::module::ModuleType, size: egui::Vec2) -> bool {
    let mut grabbed = false;
    ui.allocate_ui(egui::vec2(size.x, size.y + 34.0), |ui| {
        ui.vertical(|ui| {
            ui.set_width(size.x);
            let (preview_rect, response) = ui.allocate_exact_size(size, egui::Sense::drag());
            if response.hovered() {
                art::draw9(ui.painter(), "catalog/module-preview-hover", preview_rect.expand(3.0), 1.0, [5.0; 4], egui::Color32::WHITE);
            }
            crate::ui::module_widget::draw_preview(ui.painter(), &state.sprites, module_type, preview_rect, egui::Color32::WHITE);
            ui.add_space(3.0);
            ui.add(egui::Label::new(egui::RichText::new(module_type.title()).strong().size(11.5)).wrap());
            if response.drag_started() {
                state.drag_state = DragState::DraggingFromCatalog {
                    module_type: module_type.clone(),
                    cursor_pos: response.interact_pointer_pos().unwrap_or(preview_rect.center()),
                };
                grabbed = true;
            }
            let hover = hover_text(module_type);
            if !hover.is_empty() {
                response.on_hover_text(hover);
            }
        });
    });
    grabbed
}

// description, and who made a mod
fn hover_text(module_type: &apricott_common::module::ModuleType) -> String {
    #[cfg(feature = "mods")]
    if let Some(m) = apricott_mod::registry::find(&module_type.name) {
        let by = format!("Mod by {}, version {}", m.manifest.info.author, m.manifest.info.version);
        return if module_type.description.is_empty() { by } else { format!("{}\n{by}", module_type.description) };
    }
    module_type.description.clone()
}

const DECOR_CATEGORIES: [&str; 2] = ["Clips", "Organization"];

fn decor_in(category: &str) -> Vec<DecorEntry> {
    let items = |f: fn(&DecorItem) -> bool| CATALOG_ITEMS.iter().filter(move |i| f(i)).map(|i| DecorEntry::Item(*i));
    match category {
        "Clips" => items(|i| matches!(i, DecorItem::Clip(_))).collect(),
        _ => items(|i| matches!(i, DecorItem::Note))
            .chain(items(|i| matches!(i, DecorItem::Area)))
            .chain([DecorEntry::Draw(DecorTool::Area)])
            .collect(),
    }
}

// name and description
fn decor_text(e: DecorEntry) -> (String, String) {
    match e {
        DecorEntry::Item(item) => (item.name(), item.description()),
        DecorEntry::Draw(tool) => {
            let _ = tool;
            ("Area (draw)".to_string(), "Click, then drag on the canvas".to_string())
        }
    }
}

// returns the entry if grabbed or clicked
fn decor_tile(ui: &mut egui::Ui, e: DecorEntry, w: f32) -> Option<DecorEntry> {
    let mut out = None;
    let (name, desc) = decor_text(e);
    ui.allocate_ui(egui::vec2(w, 78.0 + 34.0), |ui| {
        ui.vertical(|ui| {
            ui.set_width(w);
            let sense = match e {
                DecorEntry::Item(_) => egui::Sense::drag(),
                DecorEntry::Draw(_) => egui::Sense::click(),
            };
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, 78.0), sense);
            art::draw9(ui.painter(), if resp.hovered() { "catalog/decor-tile-hover" } else { "catalog/decor-tile" }, rect, 1.0, [5.0; 4], egui::Color32::WHITE);
            let inner = rect.shrink(8.0);
            match e {
                DecorEntry::Item(item) => {
                    let [iw, ih] = item.size(false);
                    let scale = (inner.width() / iw as f32).min(inner.height() / ih as f32).min(2.0);
                    let r = egui::Rect::from_center_size(inner.center(), egui::vec2(iw as f32, ih as f32) * scale);
                    decor_ui::draw_item(ui.painter(), item, false, r, scale);
                }
                DecorEntry::Draw(_) => {
                    // dashed outline and a cross for draw-your-own
                    let r = inner.shrink2(egui::vec2(inner.width() * 0.15, 4.0));
                    let col = egui::Color32::from_gray(150);
                    for side in [[r.left_top(), r.right_top()], [r.right_top(), r.right_bottom()], [r.right_bottom(), r.left_bottom()], [r.left_bottom(), r.left_top()]] {
                        ui.painter().add(egui::Shape::dashed_line(&side, egui::Stroke::new(1.5_f32, col), 6.0, 4.0));
                    }
                    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, "+", egui::FontId::proportional(22.0), col);
                }
            }
            ui.add_space(3.0);
            ui.add(egui::Label::new(egui::RichText::new(name).strong().size(11.5)).wrap());
            let picked = match e {
                DecorEntry::Item(_) => resp.drag_started(),
                DecorEntry::Draw(_) => resp.clicked(),
            };
            if picked {
                out = Some(e);
            }
            resp.on_hover_text(desc);
        });
    });
    out
}
