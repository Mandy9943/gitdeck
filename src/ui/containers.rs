//! The Containers view of the sidebar: docker containers grouped by compose
//! project, with VS Code's basic actions in a right-click menu.

use egui::{CollapsingHeader, CursorIcon, Label, RichText, ScrollArea, Sense, Ui, pos2, vec2};
use gitdeck::docker::{Action, Container, Group, Image, Target, host_ports};

use crate::theme;
use crate::ui::{UiCommand, section_label};

#[derive(Default)]
pub struct DockerView {
    pub groups: Vec<Group>,
    pub images: Vec<Image>,
    pub error: Option<String>,
    pub loaded: bool,
}

impl DockerView {
    pub fn running(&self) -> usize {
        self.containers().filter(|c| c.is_running()).count()
    }

    pub fn total(&self) -> usize {
        self.containers().count()
    }

    fn containers(&self) -> impl Iterator<Item = &Container> {
        self.groups.iter().flat_map(|g| g.containers.iter())
    }
}

pub fn show_containers(ui: &mut Ui, view: &DockerView, commands: &mut Vec<UiCommand>) {
    if let Some(error) = &view.error {
        ui.label(RichText::new(error).small().color(theme::STATUS_ERROR));
        return;
    }
    if !view.loaded {
        ui.label(
            RichText::new("Reading docker…")
                .small()
                .color(theme::TEXT_MUTED),
        );
        return;
    }
    ScrollArea::vertical()
        .id_salt("containers_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let containers = format!(
                "CONTAINERS · {} running of {}",
                view.running(),
                view.total()
            );
            CollapsingHeader::new(section_label(containers))
                .id_salt("docker_containers")
                .default_open(true)
                .show(ui, |ui| {
                    for group in &view.groups {
                        show_group(ui, group, commands);
                    }
                });
            let images =
                CollapsingHeader::new(section_label(format!("IMAGES · {}", view.images.len())))
                    .id_salt("docker_images")
                    .default_open(false)
                    .show(ui, |ui| {
                        for image in &view.images {
                            show_image(ui, image, commands);
                        }
                    });
            images.header_response.context_menu(|ui| {
                if ui.button("Remove Unused Images…").clicked() {
                    commands.push(UiCommand::ConfirmDocker(
                        Action::Remove,
                        Target::DanglingImages,
                    ));
                }
            });
        });
}

fn show_image(ui: &mut Ui, image: &Image, commands: &mut Vec<UiCommand>) {
    let reference = image.reference();
    let resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add(
                Label::new(
                    RichText::new(&reference)
                        .size(12.0)
                        .color(theme::TEXT_PRIMARY),
                )
                .truncate(),
            );
            ui.label(
                RichText::new(format!("{} · {}", image.size, image.created))
                    .size(11.0)
                    .color(theme::TEXT_MUTED),
            );
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(CursorIcon::ContextMenu)
        .on_hover_text(&image.id);
    resp.context_menu(|ui| {
        if ui.button("Remove…").clicked() {
            commands.push(UiCommand::ConfirmDocker(
                Action::Remove,
                Target::Image(reference.clone()),
            ));
        }
    });
}

fn show_group(ui: &mut Ui, group: &Group, commands: &mut Vec<UiCommand>) {
    let running = group.containers.iter().filter(|c| c.is_running()).count();
    let title = group.project.as_deref().unwrap_or("Individual Containers");
    let mut text = RichText::new(title).color(theme::TEXT_BRIGHT);
    if running > 0 {
        text = RichText::new(format!("{title}  ·  {running} up")).color(theme::TEXT_BRIGHT);
    }
    let header = CollapsingHeader::new(text)
        .id_salt(("docker_group", title))
        .default_open(running > 0)
        .show(ui, |ui| {
            for c in &group.containers {
                show_container(ui, c, commands);
            }
        });
    if let Some(project) = &group.project {
        header
            .header_response
            .on_hover_text("Right-click for compose actions")
            .context_menu(|ui| project_menu(ui, project, running > 0, commands));
    }
}

fn show_container(ui: &mut Ui, c: &Container, commands: &mut Vec<UiCommand>) {
    let resp = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            paint_state(ui, c.is_running());
            ui.label(
                RichText::new(&c.image)
                    .size(12.0)
                    .color(theme::TEXT_PRIMARY),
            );
            ui.add(
                Label::new(
                    RichText::new(format!("{} - {}", c.name, c.status))
                        .size(11.0)
                        .color(theme::TEXT_MUTED),
                )
                .truncate(),
            );
        })
        .response
        .interact(Sense::click())
        .on_hover_cursor(CursorIcon::ContextMenu);
    let mut hover = format!("{}\n{}", c.name, c.status);
    if !c.ports.is_empty() {
        hover.push_str(&format!("\n{}", c.ports));
    }
    let resp = resp.on_hover_text(hover);
    if resp.double_clicked() && c.is_running() {
        commands.push(UiCommand::DockerLogs(Target::Container(c.name.clone())));
    }
    resp.context_menu(|ui| container_menu(ui, c, commands));
}

/// Green triangle while running, red square once stopped, as VS Code draws them.
fn paint_state(ui: &mut Ui, running: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(12.0, 16.0), Sense::hover());
    let c = rect.center();
    if running {
        let points = vec![
            pos2(c.x - 4.0, c.y - 5.0),
            pos2(c.x + 5.0, c.y),
            pos2(c.x - 4.0, c.y + 5.0),
        ];
        ui.painter().add(egui::Shape::convex_polygon(
            points,
            egui::Color32::TRANSPARENT,
            egui::Stroke::new(1.4, theme::STATUS_SUCCESS),
        ));
    } else {
        let square = egui::Rect::from_center_size(c, vec2(9.0, 9.0));
        ui.painter().rect_stroke(
            square,
            1.0,
            egui::Stroke::new(1.4, theme::STATUS_DELETED),
            egui::StrokeKind::Middle,
        );
    }
}

fn container_menu(ui: &mut Ui, c: &Container, commands: &mut Vec<UiCommand>) {
    let target = Target::Container(c.name.clone());
    if ui.button("View Logs").clicked() {
        commands.push(UiCommand::DockerLogs(target.clone()));
    }
    if ui
        .add_enabled(c.is_running(), egui::Button::new("Attach Shell"))
        .clicked()
    {
        commands.push(UiCommand::DockerShell(c.name.clone()));
    }
    for port in host_ports(&c.ports) {
        if ui.button(format!("Open in Browser (:{port})")).clicked() {
            ui.ctx()
                .open_url(egui::OpenUrl::new_tab(format!("http://localhost:{port}")));
        }
    }
    ui.separator();
    let toggle = if c.is_running() {
        Action::Stop
    } else {
        Action::Start
    };
    for action in [toggle, Action::Restart] {
        if ui.button(action.label()).clicked() {
            commands.push(UiCommand::Docker(action, target.clone()));
        }
    }
    ui.separator();
    if ui.button("Remove…").clicked() {
        commands.push(UiCommand::ConfirmDocker(Action::Remove, target));
    }
}

fn project_menu(ui: &mut Ui, project: &str, any_running: bool, commands: &mut Vec<UiCommand>) {
    let target = Target::Project(project.to_owned());
    if ui.button("Compose Logs").clicked() {
        commands.push(UiCommand::DockerLogs(target.clone()));
    }
    if ui.button("Compose Start").clicked() {
        commands.push(UiCommand::Docker(Action::Start, target.clone()));
    }
    if ui
        .add_enabled(any_running, egui::Button::new("Compose Stop"))
        .clicked()
    {
        commands.push(UiCommand::Docker(Action::Stop, target.clone()));
    }
    ui.separator();
    if ui.button("Compose Restart").clicked() {
        commands.push(UiCommand::Docker(Action::Restart, target.clone()));
    }
    if ui.button("Compose Down…").clicked() {
        commands.push(UiCommand::ConfirmDocker(Action::Remove, target));
    }
}
