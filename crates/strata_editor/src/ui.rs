//! The editor's panels: scene hierarchy, component inspector and diagnostics (FR-5.5).

use egui::{Color32, DragValue, RichText, Ui};
use std::collections::VecDeque;
use strata_ecs::{Entity, TypeRegistry, Value, World};

use crate::FrameStats;

/// Frames of history kept for the frame-time graph.
const HISTORY: usize = 240;
/// Frames averaged for the FPS counter.
const FPS_WINDOW: usize = 60;
/// The 60 FPS frame budget in milliseconds, drawn as a guide line.
const BUDGET_MS: f32 = 1000.0 / 60.0;
/// A registered component with this name and a string value labels its entity.
const NAME_COMPONENT: &str = "Name";

pub struct EditorUi {
    selected: Option<Entity>,
    filter: String,
    /// The last failed edit, shown in the inspector until the selection changes.
    error: Option<String>,
    frame_times_ms: VecDeque<f32>,
    last: FrameStats,
    show_hierarchy: bool,
    show_inspector: bool,
    show_diagnostics: bool,
}

impl Default for EditorUi {
    fn default() -> Self {
        Self {
            selected: None,
            filter: String::new(),
            error: None,
            frame_times_ms: VecDeque::with_capacity(HISTORY),
            last: FrameStats::default(),
            show_hierarchy: true,
            show_inspector: true,
            show_diagnostics: true,
        }
    }
}

impl EditorUi {
    /// Adds a frame to the diagnostics history. Does not allocate (NFR-5.3 holds while the
    /// overlay is closed).
    pub fn record(&mut self, stats: FrameStats) {
        if self.frame_times_ms.len() == HISTORY {
            self.frame_times_ms.pop_front();
        }
        self.frame_times_ms
            .push_back(stats.frame_time.as_secs_f32() * 1000.0);
        self.last = stats;
    }

    pub const fn selected(&self) -> Option<Entity> {
        self.selected
    }

    pub fn select(&mut self, entity: Option<Entity>) {
        if self.selected != entity {
            self.selected = entity;
            self.error = None;
        }
    }

    pub fn show(&mut self, ui: &mut Ui, world: &mut World, registry: &TypeRegistry) {
        if self.selected.is_some_and(|e| !world.is_alive(e)) {
            self.select(None);
        }
        let ctx = ui.ctx().clone();

        egui::Panel::top("strata_editor_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.strong("Strata Editor");
                ui.separator();
                ui.toggle_value(&mut self.show_hierarchy, "Hierarchy");
                ui.toggle_value(&mut self.show_inspector, "Inspector");
                ui.toggle_value(&mut self.show_diagnostics, "Diagnostics");
                ui.separator();
                ui.weak("F12 closes");
            });
        });

        // First-use layout: Hierarchy top left, Diagnostics bottom left, Inspector on the
        // right. Panels can then be moved and resized freely.
        let screen = ctx.content_rect();
        let margin = 12.0;
        let top = 44.0;
        let diagnostics_height = 190.0;
        let left_height = (screen.height() - top - diagnostics_height - 3.0 * margin).max(120.0);

        let mut open = self.show_hierarchy;
        egui::Window::new("Hierarchy")
            .open(&mut open)
            .default_pos([margin, top])
            .default_size([230.0, left_height])
            .show(&ctx, |ui| self.hierarchy(ui, world, registry));
        self.show_hierarchy = open;

        let mut open = self.show_inspector;
        egui::Window::new("Inspector")
            .open(&mut open)
            .default_pos([(screen.width() - 330.0 - margin).max(260.0), top])
            .default_size([330.0, (screen.height() - top - 2.0 * margin).max(160.0)])
            .show(&ctx, |ui| self.inspector(ui, world, registry));
        self.show_inspector = open;

        let mut open = self.show_diagnostics;
        egui::Window::new("Diagnostics")
            .open(&mut open)
            .default_pos([
                margin,
                (screen.height() - diagnostics_height - margin).max(top),
            ])
            .default_size([300.0, diagnostics_height])
            .show(&ctx, |ui| self.diagnostics(ui, world));
        self.show_diagnostics = open;
    }

    fn hierarchy(&mut self, ui: &mut Ui, world: &mut World, registry: &TypeRegistry) {
        ui.horizontal(|ui| {
            if ui
                .button("Spawn")
                .on_hover_text("Spawn an empty entity")
                .clicked()
            {
                let entity = world.spawn(());
                self.select(Some(entity));
            }
            let selected = self.selected;
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Duplicate"))
                .on_hover_text("Spawn a copy with the same registered components")
                .clicked()
                && let Some(entity) = selected
            {
                let copy = duplicate(world, registry, entity);
                self.select(Some(copy));
            }
            if ui
                .add_enabled(selected.is_some(), egui::Button::new("Despawn"))
                .clicked()
                && let Some(entity) = selected
            {
                world.despawn(entity);
                self.select(None);
            }
        });
        ui.add(egui::TextEdit::singleline(&mut self.filter).hint_text("Filter"));
        ui.separator();

        let filter = self.filter.to_lowercase();
        let entities: Vec<Entity> = world.iter_entities().collect();
        ui.weak(format!("{} entities", entities.len()));
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entity in entities {
                    let components = registry.components_of(world, entity);
                    let label = entity_label(entity, &components);
                    let names = components
                        .iter()
                        .map(|(name, _)| *name)
                        .filter(|name| *name != NAME_COMPONENT)
                        .collect::<Vec<_>>()
                        .join(", ");
                    if !filter.is_empty()
                        && !label.to_lowercase().contains(&filter)
                        && !names.to_lowercase().contains(&filter)
                    {
                        continue;
                    }
                    let selected = self.selected == Some(entity);
                    let response =
                        ui.selectable_label(selected, label)
                            .on_hover_text(if names.is_empty() {
                                "No registered components".to_owned()
                            } else {
                                names
                            });
                    if response.clicked() {
                        self.select(Some(entity));
                    }
                }
            });
    }

    fn inspector(&mut self, ui: &mut Ui, world: &mut World, registry: &TypeRegistry) {
        let Some(entity) = self.selected else {
            ui.weak("Select an entity in the Hierarchy.");
            return;
        };
        let components = registry.components_of(world, entity);
        ui.heading(entity_label(entity, &components));
        if let Some(error) = &self.error {
            ui.colored_label(Color32::from_rgb(255, 110, 100), error);
        }
        if components.is_empty() {
            ui.weak("No registered components.");
        }
        let mut remove = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (name, mut value) in components {
                    let mut changed = false;
                    egui::CollapsingHeader::new(RichText::new(name).strong())
                        .id_salt(name)
                        .default_open(true)
                        .show(ui, |ui| {
                            changed = edit_value(ui, &mut value);
                            if ui.small_button("Remove component").clicked() {
                                remove = Some(name);
                            }
                        });
                    if changed && let Some(registration) = registry.get(name) {
                        // Live edit: the component is rebuilt from the edited value.
                        self.error = registration
                            .insert(world, entity, &value)
                            .err()
                            .map(|e| e.to_string());
                    }
                }
            });
        if let Some(registration) = remove.and_then(|name| registry.get(name)) {
            registration.remove(world, entity);
        }
    }

    fn diagnostics(&self, ui: &mut Ui, world: &World) {
        let recent = self.frame_times_ms.iter().rev().take(FPS_WINDOW);
        let (sum, count) = recent.fold((0.0, 0_u16), |(s, n), ms| (s + ms, n + 1));
        let average = if count == 0 {
            0.0
        } else {
            sum / f32::from(count)
        };
        let fps = if average > 0.0 { 1000.0 / average } else { 0.0 };
        let worst = self.frame_times_ms.iter().copied().fold(0.0_f32, f32::max);

        egui::Grid::new("diagnostics_grid")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label("FPS");
                ui.monospace(format!("{fps:.0}"));
                ui.end_row();
                ui.label("Frame time");
                ui.monospace(format!(
                    "{:.2} ms (avg {average:.2}, max {worst:.2})",
                    self.last.frame_time.as_secs_f64() * 1000.0
                ));
                ui.end_row();
                ui.label("Draw calls");
                ui.monospace(self.last.draw_calls.to_string());
                ui.end_row();
                if self.last.meshes_drawn + self.last.meshes_culled > 0 {
                    ui.label("Meshes");
                    ui.monospace(format!(
                        "{} drawn, {} culled",
                        self.last.meshes_drawn, self.last.meshes_culled
                    ));
                    ui.end_row();
                }
                ui.label("Entities");
                ui.monospace(world.iter_entities().count().to_string());
                ui.end_row();
            });
        self.frame_graph(ui, worst);
    }

    /// Frame times (ms) as a line, newest on the right, with the 60 FPS budget marked.
    fn frame_graph(&self, ui: &mut Ui, worst: f32) {
        let width = ui.available_width().max(120.0);
        let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 64.0), egui::Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);

        let scale = worst.max(BUDGET_MS * 2.0);
        let y_of = |ms: f32| rect.bottom() - (ms / scale).min(1.0) * rect.height();
        let budget_y = y_of(BUDGET_MS);
        painter.hline(
            rect.x_range(),
            budget_y,
            egui::Stroke::new(1.0, Color32::from_rgb(90, 160, 90)),
        );
        painter.text(
            egui::pos2(rect.left() + 4.0, budget_y - 2.0),
            egui::Align2::LEFT_BOTTOM,
            "16.7 ms",
            egui::FontId::monospace(10.0),
            Color32::from_rgb(90, 160, 90),
        );

        #[allow(clippy::cast_precision_loss)] // At most `HISTORY` points.
        let step = rect.width() / (HISTORY - 1) as f32;
        let start = HISTORY - self.frame_times_ms.len();
        #[allow(clippy::cast_precision_loss)]
        let points: Vec<egui::Pos2> = self
            .frame_times_ms
            .iter()
            .enumerate()
            .map(|(i, &ms)| egui::pos2(rect.left() + (start + i) as f32 * step, y_of(ms)))
            .collect();
        painter.add(egui::Shape::line(
            points,
            egui::Stroke::new(1.5, ui.visuals().widgets.active.fg_stroke.color),
        ));
    }
}

/// The entity's `Name` component if it has a string one, then its id (`index v generation`).
fn entity_label(entity: Entity, components: &[(&str, Value)]) -> String {
    let id = format!("{}v{}", entity.index(), entity.generation());
    components
        .iter()
        .find_map(|(name, value)| match value {
            Value::Str(text) if *name == NAME_COMPONENT && !text.is_empty() => {
                Some(format!("{text} ({id})"))
            }
            _ => None,
        })
        .unwrap_or_else(|| format!("Entity {id}"))
}

/// Spawns an entity with copies of `entity`'s registered components.
pub fn duplicate(world: &mut World, registry: &TypeRegistry, entity: Entity) -> Entity {
    let copy = world.spawn(());
    let components: Vec<(String, Value)> = registry
        .components_of(world, entity)
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect();
    for (name, value) in components {
        if let Some(registration) = registry.get(&name)
            && let Err(e) = registration.insert(world, copy, &value)
        {
            log::warn!("Duplicate of {entity} lost a component: {e}");
        }
    }
    copy
}

/// Draws an editor for `value`; returns whether the user changed it this frame.
pub fn edit_value(ui: &mut Ui, value: &mut Value) -> bool {
    edit_value_in(ui, value, false)
}

fn edit_nested(ui: &mut Ui, value: &mut Value) -> bool {
    edit_value_in(ui, value, true)
}

fn edit_value_in(ui: &mut Ui, value: &mut Value, nested: bool) -> bool {
    match value {
        Value::Bool(b) => ui.checkbox(b, "").changed(),
        Value::Int(i) => ui.add(DragValue::new(i)).changed(),
        Value::Float(f) => ui
            .add(DragValue::new(f).speed(0.05).max_decimals(3))
            .changed(),
        Value::Str(s) => ui.text_edit_singleline(s).changed(),
        Value::Entity(e) => {
            ui.monospace(e.to_string());
            false
        }
        Value::Option(None) => {
            ui.weak("None");
            false
        }
        Value::Option(Some(inner)) => edit_value_in(ui, inner, nested),
        Value::Seq(items) if items.len() <= 4 && items.iter().all(is_scalar) => {
            // Vectors and colours: one row.
            ui.horizontal(|ui| {
                let mut changed = false;
                for (i, item) in items.iter_mut().enumerate() {
                    ui.push_id(i, |ui| changed |= edit_nested(ui, item));
                }
                changed
            })
            .inner
        }
        Value::Seq(items) => {
            let mut changed = false;
            if items.is_empty() {
                ui.weak("(empty)");
            }
            for (i, item) in items.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.horizontal(|ui| {
                        ui.weak(format!("[{i}]"));
                        changed |= edit_nested(ui, item);
                    });
                });
            }
            changed
        }
        Value::Map(fields) if !nested => {
            // A component's own fields: aligned in a grid.
            let mut changed = false;
            let id = ui.next_auto_id();
            egui::Grid::new(id).num_columns(2).show(ui, |ui| {
                for (name, field) in fields.iter_mut() {
                    ui.label(name.as_str());
                    ui.push_id(name.as_str(), |ui| changed |= edit_nested(ui, field));
                    ui.end_row();
                }
            });
            changed
        }
        Value::Map(fields) => {
            // Inside a grid cell a second grid is laid out with the wrong height, so nested
            // structs use plain rows.
            ui.vertical(|ui| {
                let mut changed = false;
                for (name, field) in fields.iter_mut() {
                    ui.push_id(name.as_str(), |ui| {
                        ui.horizontal(|ui| {
                            ui.label(name.as_str());
                            changed |= edit_nested(ui, field);
                        });
                    });
                }
                changed
            })
            .inner
        }
    }
}

const fn is_scalar(value: &Value) -> bool {
    matches!(value, Value::Bool(_) | Value::Int(_) | Value::Float(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use strata_core::Transform2D;
    use strata_ecs::Reflect;

    #[test]
    fn entities_are_labelled_by_name() {
        let entity = Entity::from_bits(3);
        let named = [("Name", Value::Str("Player".into()))];
        assert_eq!(entity_label(entity, &named), "Player (3v0)");
        assert_eq!(entity_label(entity, &[]), "Entity 3v0");
    }

    #[test]
    fn duplicate_copies_registered_components() {
        let mut world = World::new();
        let registry = TypeRegistry::with_core_types();
        let original = world.spawn((Transform2D::from_xy(1.0, 2.0), 7_u8));
        let copy = duplicate(&mut world, &registry, original);
        assert_ne!(copy, original);
        assert_eq!(
            world.get::<Transform2D>(copy).map(|t| t.position),
            Some(Transform2D::from_xy(1.0, 2.0).position)
        );
        // Unregistered components are not copied.
        assert!(!world.has::<u8>(copy));
    }

    #[test]
    fn value_editor_reports_edits() {
        let ctx = egui::Context::default();
        let mut value = Transform2D::default().to_value();
        let mut changed = true;
        ctx.run_ui(egui::RawInput::default(), |ui| {
            changed = edit_value(ui, &mut value);
        })
        .drop_without_applying_deltas();
        assert!(!changed, "drawing alone must not report a change");
        assert_eq!(value, Transform2D::default().to_value());
    }
}
