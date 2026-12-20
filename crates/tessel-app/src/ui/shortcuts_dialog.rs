use egui::{CornerRadius, Frame, Margin, RichText, Stroke};

use super::theme::tokens;

struct ShortcutEntry {
    keys: &'static str,
    action: &'static str,
}

struct ShortcutSection {
    title: &'static str,
    entries: &'static [ShortcutEntry],
}

const SECTIONS: &[ShortcutSection] = &[
    ShortcutSection {
        title: "3D Viewport Navigation",
        entries: &[
            ShortcutEntry {
                keys: "RMB Drag / Alt + LMB",
                action: "Orbit 3D camera around target (LMB directly in Handfree mode)",
            },
            ShortcutEntry {
                keys: "MMB Drag / Shift + RMB",
                action: "Pan 3D camera target (LMB directly in Pan View mode)",
            },
            ShortcutEntry {
                keys: "H / V (Pan View Mode)",
                action: "Toggle Horizontal XZ / Vertical Y pan axis lock",
            },
            ShortcutEntry {
                keys: "WASD / Arrows (Walk Mode)",
                action: "Walk 3D camera horizontally (Shift to sprint, Drag to look, Esc to exit)",
            },
            ShortcutEntry {
                keys: "Scroll Wheel",
                action: "Zoom 3D camera in / out",
            },
            ShortcutEntry {
                keys: "F",
                action: "Focus camera on selected object or scene bounds",
            },
            ShortcutEntry {
                keys: "Shift + F / Shift + Reset HUD",
                action: "Reset 3D camera to default origin",
            },
        ],
    },
    ShortcutSection {
        title: "View Renderer Walkthrough (Read-Only)",
        entries: &[
            ShortcutEntry {
                keys: "WASD / Arrows",
                action: "Move horizontally (Camera Walk Noclip & Spawn Character Helper)",
            },
            ShortcutEntry {
                keys: "Q / E (Camera Walk Noclip)",
                action: "Move vertically down / up through walls and interiors",
            },
            ShortcutEntry {
                keys: "Space (Spawn Character Helper)",
                action: "Jump with gravity & collision (presets or custom height & step-up)",
            },
            ShortcutEntry {
                keys: "C (Spawn Character Helper)",
                action: "Toggle First-Person Eye-Cam vs Third-Person orbit view",
            },
            ShortcutEntry {
                keys: "L (1st Person Eye-Cam)",
                action: "Toggle relative mouse pointer lock for 360° look (Esc unlocks first)",
            },
            ShortcutEntry {
                keys: "Shift",
                action: "Sprint faster while inspecting in View Renderer",
            },
            ShortcutEntry {
                keys: "Esc",
                action: "Exit View Renderer and return to authoring mode",
            },
        ],
    },
    ShortcutSection {
        title: "Studio Layout & Panels",
        entries: &[
            ShortcutEntry {
                keys: "T",
                action: "Toggle Left Toolbar",
            },
            ShortcutEntry {
                keys: "N",
                action: "Toggle Right Sidebar",
            },
            ShortcutEntry {
                keys: "Ctrl/Cmd + \\",
                action: "Toggle Clean Viewport preset vs Default layout",
            },
        ],
    },
    ShortcutSection {
        title: "3D Gizmos, Gadgets & Authoring",
        entries: &[
            ShortcutEntry {
                keys: "W / E / R",
                action: "Switch 3D Transform Gizmo: Move (axes + XY/XZ/YZ planes) / Rotate / Scale",
            },
            ShortcutEntry {
                keys: "Click Camera Gizmo / Target",
                action:
                    "Select Showcase Camera to show Move Gizmo for rig position or look-at target",
            },
            ShortcutEntry {
                keys: "Drag Sun Gizmo",
                action: "Adjust directional sunlight azimuth & elevation (screen-view POV)",
            },
            ShortcutEntry {
                keys: "Drag Camera Gizmo",
                action: "Move Showcase Camera freely in view plane (aimed at target)",
            },
            ShortcutEntry {
                keys: "Shift + Drag Cam Gizmo",
                action: "Pan Showcase Camera target",
            },
            ShortcutEntry {
                keys: "Ctrl/Cmd + Drag or Scroll (Cam)",
                action: "Dolly Showcase Camera closer / further from target",
            },
            ShortcutEntry {
                keys: "2x Click Camera Gizmo",
                action: "Snap viewport camera to Showcase Camera view",
            },
            ShortcutEntry {
                keys: "X / Y / Z (Rotate Gizmo)",
                action: "Toggle Free / X / Y / Z axis lock while rotating",
            },
            ShortcutEntry {
                keys: "Shift (Rotate / Scale Gizmo)",
                action: "Snap rotation to 15° increments / uniform scale",
            },
            ShortcutEntry {
                keys: "Alt + Click (Voxel)",
                action: "Sample voxel color (Eyedropper)",
            },
            ShortcutEntry {
                keys: "Shift + Click (Place Primitive)",
                action: "Keep Place Primitive active for repeated placement",
            },
            ShortcutEntry {
                keys: "RMB / Esc (Place Primitive)",
                action: "Cancel Place Primitive tool",
            },
            ShortcutEntry {
                keys: "Esc",
                action:
                    "Cancel active drag, deselect camera gizmo, exit Pan/Orbit/Walk, or close modal",
            },
        ],
    },
    ShortcutSection {
        title: "Voxel Mode (3D Voxel Sculpting)",
        entries: &[
            ShortcutEntry {
                keys: "Q",
                action: "Switch to Select / Transform Object tool (exit voxel sculpting)",
            },
            ShortcutEntry {
                keys: "B / C / P",
                action: "Select Voxel Place (B), Erase (C), or Paint (P) — click or continuous drag",
            },
            ShortcutEntry {
                keys: "G / O / I",
                action: "Select Voxel Box Fill (G, click stamp or drag-to-box), Ellipsoid (O), or Eyedropper (I)",
            },
            ShortcutEntry {
                keys: "X / Y / Z (Voxel Mode)",
                action: "Toggle 3D Voxel Mirror Symmetry on X, Y, or Z axis",
            },
            ShortcutEntry {
                keys: "Shift + Drag (Box Fill)",
                action: "Adjust vertical Y height while dragging a Box Fill region",
            },
        ],
    },
    ShortcutSection {
        title: "Low-Poly Edit Mode (Sub-Element Editing)",
        entries: &[
            ShortcutEntry {
                keys: "Tab (Low-Poly Mode)",
                action: "Toggle between Object Mode and Edit Mode on selected mesh",
            },
            ShortcutEntry {
                keys: "1 / 2 / 3 (Edit Mode)",
                action: "Switch sub-element selection: Vertex / Edge / Face",
            },
            ShortcutEntry {
                keys: "Click / Shift + Click",
                action: "Single-select or multi-select toggle vertices, edges, or faces",
            },
            ShortcutEntry {
                keys: "B (Edit Mode)",
                action: "Cycle Marquee Box / Lasso selection (Shift adds, Ctrl/Cmd subtracts)",
            },
            ShortcutEntry {
                keys: "Alt + Click (Edit Mode)",
                action: "Select connected quad Edge-Loop or Face-Loop (Alt+Shift toggles)",
            },
            ShortcutEntry {
                keys: "Scroll Wheel (Prop Drag / Loop Cut)",
                action: "Adjust Proportional Editing radius during drag, or Loop Cut cuts on hover",
            },
            ShortcutEntry {
                keys: "W / E / R (Edit Mode)",
                action: "Move / Rotate / Scale selected sub-elements with live preview & Undo",
            },
            ShortcutEntry {
                keys: "O (Edit Mode)",
                action:
                    "Toggle Proportional Editing falloff radius (drag viewport ring rim handle)",
            },
            ShortcutEntry {
                keys: "M (Edit Mode)",
                action: "Toggle Live Mirror-X symmetry",
            },
            ShortcutEntry {
                keys: "A (Edit Mode)",
                action: "Toggle Select All / Clear sub-element selection",
            },
            ShortcutEntry {
                keys: "Extrude / Inset / Bevel / Loop Cut",
                action: "Drag in viewport for live preview, release to commit (Esc / RMB cancels)",
            },
            ShortcutEntry {
                keys: "Esc (Edit Mode)",
                action: "Cancel active poly tool, clear selection, or exit Edit Mode",
            },
        ],
    },
    ShortcutSection {
        title: "2D Pixel Mode",
        entries: &[
            ShortcutEntry {
                keys: "MMB / RMB Drag",
                action: "Pan 2D pixel canvas",
            },
            ShortcutEntry {
                keys: "Scroll Wheel",
                action: "Zoom 2D pixel canvas",
            },
            ShortcutEntry {
                keys: "F",
                action: "Fit 2D pixel canvas to viewport",
            },
            ShortcutEntry {
                keys: "B / E / G / I",
                action: "Pencil / Eraser / Paint Bucket / Eyedropper tool",
            },
            ShortcutEntry {
                keys: "L / R / O / M",
                action: "Line / Rectangle / Circle-Ellipse / Selection Marquee tool",
            },
            ShortcutEntry {
                keys: "[ / ]",
                action: "Decrease / increase Pixel Brush Size (1..=16 px)",
            },
            ShortcutEntry {
                keys: "Cmd/Ctrl + C / V",
                action: "Copy / Paste active pixel marquee selection",
            },
            ShortcutEntry {
                keys: "Delete / Esc (Selection)",
                action: "Clear pixels inside selection / clear marquee selection",
            },
            ShortcutEntry {
                keys: "Alt + Click",
                action: "Sample pixel color (Eyedropper)",
            },
            ShortcutEntry {
                keys: "X / Y",
                action: "Toggle horizontal / vertical pixel symmetry",
            },
            ShortcutEntry {
                keys: "Left / Right / Home",
                action: "Previous / next animation frame / rewind to frame 0",
            },
        ],
    },
    ShortcutSection {
        title: "Character Animation",
        entries: &[
            ShortcutEntry {
                keys: "Space",
                action: "Play / Pause character animation",
            },
            ShortcutEntry {
                keys: "Left / Right",
                action: "Step backward / forward 1 animation frame",
            },
            ShortcutEntry {
                keys: "Home",
                action: "Rewind animation playback to 0.00s",
            },
        ],
    },
    ShortcutSection {
        title: "Global, Panels & Project Files",
        entries: &[
            ShortcutEntry {
                keys: "Cmd/Ctrl + K",
                action: "Open / close Command Palette (Up/Down + Enter to run)",
            },
            ShortcutEntry {
                keys: "?",
                action: "Open / close Shortcut Keys reference modal",
            },
            ShortcutEntry {
                keys: "1 / 2 / 3 / 4",
                action: "Switch mode: Pixel / Voxel / Low-Poly / Character",
            },
            ShortcutEntry {
                keys: "Cmd/Ctrl + Z",
                action: "Undo last command",
            },
            ShortcutEntry {
                keys: "Cmd/Ctrl + Y / Cmd/Ctrl+Shift+Z",
                action: "Redo undone command",
            },
            ShortcutEntry {
                keys: "Cmd/Ctrl + D / Delete",
                action: "Duplicate / delete selected node",
            },
            ShortcutEntry {
                keys: "Enter / Esc (Outliner Rename)",
                action: "Confirm / cancel inline node rename",
            },
            ShortcutEntry {
                keys: "Cmd/Ctrl + N / Cmd/Ctrl + O",
                action: "New project / Open .tessel project",
            },
            ShortcutEntry {
                keys: "Cmd/Ctrl + S / Cmd/Ctrl+Shift+S",
                action: "Save project / Save As...",
            },
            ShortcutEntry {
                keys: "Cmd/Ctrl + I / Cmd/Ctrl + E",
                action: "Import 3D mesh (.obj / .glb) / Export asset",
            },
        ],
    },
];

/// Displays a modal window cataloging all keyboard and mouse shortcuts in Tessel.
pub fn show_shortcuts_dialog(ctx: &egui::Context, open: &mut bool) {
    if !*open {
        return;
    }

    let mut is_open = *open;
    let mut close_clicked = false;

    egui::Window::new("Shortcut Keys")
        .open(&mut is_open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(580.0, 490.0))
        .show(ctx, |ui| {
            ui.label(
                RichText::new("All keyboard and mouse shortcuts across Tessel modes.")
                    .size(11.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add_space(6.0);
            ui.separator();
            ui.add_space(4.0);

            egui::ScrollArea::vertical()
                .max_height(398.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (idx, section) in SECTIONS.iter().enumerate() {
                        if idx > 0 {
                            ui.add_space(8.0);
                        }
                        ui.label(
                            RichText::new(section.title)
                                .strong()
                                .size(12.5)
                                .color(tokens::PRIMARY),
                        );
                        ui.add_space(4.0);

                        Frame::NONE
                            .fill(tokens::SURFACE_HIGH)
                            .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT))
                            .corner_radius(CornerRadius::same(4))
                            .inner_margin(Margin::symmetric(8, 6))
                            .show(ui, |ui| {
                                egui::Grid::new(format!("shortcuts_grid_{idx}"))
                                    .num_columns(2)
                                    .spacing(egui::vec2(12.0, 5.0))
                                    .min_col_width(210.0)
                                    .show(ui, |ui| {
                                        for entry in section.entries {
                                            ui.label(
                                                RichText::new(entry.keys)
                                                    .strong()
                                                    .monospace()
                                                    .size(11.0)
                                                    .color(tokens::ON_SURFACE),
                                            );
                                            ui.label(
                                                RichText::new(entry.action)
                                                    .size(11.0)
                                                    .color(tokens::ON_SURFACE_VARIANT),
                                            );
                                            ui.end_row();
                                        }
                                    });
                            });
                    }
                });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close (Esc)").clicked() {
                        close_clicked = true;
                    }
                });
            });
        });

    *open = is_open && !close_clicked;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_dialog_renders_all_sections() {
        assert!(SECTIONS.len() >= 5);
        assert!(SECTIONS
            .iter()
            .flat_map(|s| s.entries.iter())
            .any(|e| e.keys.contains("MMB Drag") && e.action.contains("Pan")));

        let ctx = egui::Context::default();
        let mut open = true;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw, |ctx| {
            show_shortcuts_dialog(ctx, &mut open);
        });
        assert!(open);
        assert!(!out.shapes.is_empty());
    }
}
