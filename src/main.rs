#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod duplicates;

use duplicates::{DuplicateEntry, compare, preview_text, scan_dir};
use eframe::egui;
use egui_extras::{Column, TableBuilder};
use std::{
    collections::HashSet,
    fs::File,
    io::Write,
    path::{Path, PathBuf},
};


const GROUP_W: f32 = 56.0;
const MATCH_W: f32 = 110.0;
const SIZE_W: f32 = 80.0;
const SCROLL_RESERVE: f32 = 16.0;
const CELL_SAFETY: f32 = 14.0;
const ROW_PAD_Y: f32 = 0.0;
const PREVIEW_CHARS: usize = 30_000;

struct Preview {
    name: String,
    path: PathBuf,
    size: u64,
    text: Option<String>,
    truncated: bool,
}

#[derive(Default)]
struct App {
    folder: Option<PathBuf>,
    found_entries: Vec<DuplicateEntry>,
    loading: bool,
    selected: HashSet<PathBuf>,
    anchor: Option<usize>,
    confirm_delete: bool,
    confirm_archive: bool,
    status: String,
    preview: Option<Preview>,
    row_heights: Vec<f32>,
    heights_key: Option<(i32, i32)>,
}

impl App {
    fn scan(&mut self) {
        let Some(folder) = &self.folder else { return };
        let files = scan_dir(folder);
        self.found_entries = compare(&files);
        self.invalidate_layout();
    }

    fn invalidate_layout(&mut self) {
        self.row_heights.clear();
        self.heights_key = None;
    }

    fn drop_stale_preview(&mut self) {
        if self.preview.as_ref().is_some_and(|p| !p.path.exists()) {
            self.preview = None;
        }
    }

    fn load_preview(&mut self, index: usize) {
        let d = &self.found_entries[index];
        let (text, truncated) = match preview_text(&d.file.path, PREVIEW_CHARS) {
            Some((t, tr)) => (Some(t), tr),
            None => (None, false),
        };
        self.preview = Some(Preview {
            name: d.file.name.clone(),
            path: d.file.path.clone(),
            size: d.file.size,
            text,
            truncated,
        });
    }

    fn handle_click(&mut self, index: usize, mods: egui::Modifiers) {
        let path = self.found_entries[index].file.path.clone();

        if mods.shift {
            let a = self.anchor.unwrap_or(index);
            let (lo, hi) = (a.min(index), a.max(index));
            self.selected.clear();
            for d in &self.found_entries[lo..=hi] {
                self.selected.insert(d.file.path.clone());
            }
        } else if mods.command {
            if !self.selected.remove(&path) {
                self.selected.insert(path);
            }
            self.anchor = Some(index);
        } else {
            self.selected.clear();
            self.selected.insert(path);
            self.anchor = Some(index);
        }
        self.load_preview(index);
    }

    fn select_all_but_one(&mut self) {
        let mut seen = HashSet::new();
        self.selected.clear();
        for d in &self.found_entries {
            if !seen.insert(d.file.hash) {
                self.selected.insert(d.file.path.clone());
            }
        }
    }

    fn delete_selected(&mut self) {
        let mut deleted = HashSet::<PathBuf>::new();
        for path in &self.selected {
            if trash::delete(path).is_ok() {
                deleted.insert(path.clone());
            }
        }
        let failed = self.selected.len() - deleted.len();
        self.found_entries.retain(|d| !deleted.contains(&d.file.path));
        self.selected.clear();
        self.anchor = None;
        self.invalidate_layout();
        self.drop_stale_preview();
        self.status = format!("В корзину перемещено: {}, ошибок: {}", deleted.len(), failed);
    }

    fn archive_selected(&mut self) {
        let Some(archive_path) = rfd::FileDialog::new()
            .set_file_name("duplicates.zip")
            .add_filter("ZIP-архив", &["zip"])
            .save_file()
        else {
            return;
        };

        let report = match write_archive(self.selected.iter(), &archive_path) {
            Ok(r) => r,
            Err(e) => {
                self.status = e;
                return;
            }
        };

        let mut deleted = HashSet::<PathBuf>::new();
        for path in &report.archived {
            if std::fs::remove_file(path).is_ok() {
                deleted.insert(path.clone());
            }
        }

        self.found_entries.retain(|d| !deleted.contains(&d.file.path));
        self.selected.clear();
        self.anchor = None;
        self.invalidate_layout();
        self.drop_stale_preview();
        self.status = format!(
            "В архив добавлено: {}, ошибок: {}",
            report.archived.len(),
            report.failed
        );

        let _ = show_in_folder(&archive_path);
    }

    fn show(&mut self, ui: &mut egui::Ui) {
        ui.global_style_mut(|s| s.interaction.selectable_labels = false);

        if self.loading {
            self.scan();
            self.loading = false;
        }

        egui::Panel::right("preview_panel")
            .resizable(true)
            .default_size(440.0)
            .size_range(260.0..=720.0)
            .show(ui, |ui| self.preview_ui(ui));

        egui::CentralPanel::default().show(ui, |ui| {
            self.top_bar(ui);
            ui.separator();

            if self.loading {
                ui.add_space(40.0);
                ui.vertical_centered(|ui| {
                    ui.heading("Поиск дубликатов...");
                    ui.label("Может занять некоторое время");
                });
            } else {
                self.results_ui(ui);
            }
        });

        self.dialogs(ui.ctx());
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        const H: f32 = 28.0;
        const CHOOSE_W: f32 = 150.0;
        const FIND_W: f32 = 180.0;

        ui.horizontal(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let label_w = (ui.available_width() - CHOOSE_W - FIND_W - 2.0 * gap).max(150.0);

            if ui.add_sized([CHOOSE_W, H], egui::Button::new("Выбрать папку")).clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    self.folder = Some(dir);
                }
            }

            let (rect, response) = ui.allocate_exact_size(egui::vec2(label_w, H), egui::Sense::hover());
            ui.painter().rect(rect, 4.0, ui.visuals().extreme_bg_color, ui.visuals().widgets.noninteractive.bg_stroke, egui::StrokeKind::Inside);

            let inner = rect.shrink2(egui::vec2(8.0, 0.0));
            let mut label_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            match &self.folder {
                Some(dir) => {
                    label_ui.add(egui::Label::new(dir.display().to_string()).truncate());
                }
                None => {
                    label_ui.add(
                        egui::Label::new(egui::RichText::new("Папка не выбрана").weak()).truncate(),
                    );
                }
            }
            if let Some(dir) = &self.folder {
                response.on_hover_text(dir.display().to_string());
            }

            let can_scan = self.folder.is_some();
            let find = ui
                .add_enabled_ui(can_scan, |ui| {
                    ui.add_sized([FIND_W, H], egui::Button::new("Найти дубликаты"))
                })
                .inner;
            if find.clicked() {
                self.loading = true;
                self.found_entries.clear();
                self.selected.clear();
                self.anchor = None;
                self.preview = None;
                self.status.clear();
                self.confirm_delete = false;
                self.confirm_archive = false;
                self.invalidate_layout();
                ui.ctx().request_repaint();
            }
        });
    }

    fn results_ui(&mut self, ui: &mut egui::Ui) {
        let groups = self.found_entries.last().map_or(0, |d| d.group);
        ui.label(format!("Найдено: {} (групп: {groups})", self.found_entries.len()));

        if !self.found_entries.is_empty() {
            self.toolbar_ui(ui);
        }
        if !self.status.is_empty() {
            ui.label(&self.status);
        }

        let rest = (ui.available_width() - GROUP_W - MATCH_W - SIZE_W - SCROLL_RESERVE).max(300.0);
        let name_w = (rest * 0.32).clamp(150.0, 400.0);
        let path_w = (rest - name_w).max(150.0);
        self.ensure_row_heights(ui, name_w, path_w);

        let mods = ui.input(|i| i.modifiers);
        let mut clicked: Option<usize> = None;

        ui.scope(|ui| {
            ui.style_mut().visuals.table.cell_margin = egui::Margin::symmetric(4, 2);
            ui.spacing_mut().item_spacing.y = 0.0;

            TableBuilder::new(ui)
                .striped(true)
                .sense(egui::Sense::click())
                .auto_shrink([false, false])
                .column(Column::exact(GROUP_W))
                .column(Column::exact(name_w))
                .column(Column::exact(MATCH_W))
                .column(Column::exact(SIZE_W))
                .column(Column::remainder())
                .header(24.0, |mut header| {
                    header.col(|ui| {
                        ui.strong("Группа");
                    });
                    header.col(|ui| {
                        ui.strong("Имя");
                    });
                    header.col(|ui| {
                        ui.strong("Совпадение");
                    });
                    header.col(|ui| {
                        ui.strong("Размер");
                    });
                    header.col(|ui| {
                        ui.strong("Путь");
                    });
                })
                .body(|body| {
                    body.heterogeneous_rows(self.row_heights.iter().copied(), |mut row| {
                        let i = row.index();
                        let d = &self.found_entries[i];
                        row.set_selected(self.selected.contains(&d.file.path));
                        row.set_overline(i > 0 && self.found_entries[i - 1].group != d.group);
                        row.col(|ui| {
                            ui.label(format!("#{}", d.group));
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(&d.file.name).wrap());
                        });
                        row.col(|ui| {
                            ui.colored_label(d.match_type.color(), d.match_type.label());
                        });
                        row.col(|ui| {
                            ui.label(fmt_size(d.file.size));
                        });
                        row.col(|ui| {
                            ui.add(egui::Label::new(d.file.path.display().to_string()).wrap());
                        });
                        if row.response().clicked() {
                            clicked = Some(i);
                        }
                    });
                });
        });

        if let Some(i) = clicked {
            self.handle_click(i, mods);
        }
    }

    fn toolbar_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui.button("Выбрать всё").clicked() {
                self.selected = self.found_entries.iter().map(|d| d.file.path.clone()).collect();
            }
            if ui.button("Снять выбор").clicked() {
                self.selected.clear();
            }
            if ui.button("Оставить по одному").clicked() {
                self.select_all_but_one();
            }

            ui.separator();

            let n = self.selected.len();
            if ui.add_enabled(n > 0, egui::Button::new(format!("В корзину ({n})"))).clicked() {
                self.confirm_delete = true;
            }
            if ui.add_enabled(n > 0, egui::Button::new(format!("Архивировать ({n})"))).clicked() {
                self.confirm_archive = true;
            }
            if ui.add_enabled(n == 1, egui::Button::new("Показать в папке")).clicked() {
                if let Some(p) = self.selected.iter().next() {
                    if let Err(e) = show_in_folder(p) {
                        self.status = format!("Не удалось открыть проводник: {e}");
                    }
                }
            }
        });
    }

    fn preview_ui(&self, ui: &mut egui::Ui) {
        ui.heading("Предпросмотр");
        ui.separator();

        let Some(p) = &self.preview else {
            ui.weak("Выберите файл в списке");
            return;
        };

        ui.label(egui::RichText::new(&p.name).strong());
        ui.add(egui::Label::new(egui::RichText::new(p.path.display().to_string()).weak()).wrap());
        ui.weak(fmt_size(p.size));
        ui.add(egui::Label::new(egui::RichText::new(format!("{:?}", p.path)).weak().small()).wrap());
        ui.separator();

        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| match &p.text {
            Some(text) => {
                ui.add(egui::Label::new(text.as_str()).wrap().selectable(true));
                if p.truncated {
                    ui.add_space(6.0);
                    ui.weak("… показано только начало документа");
                }
            }
            None => {
                ui.weak("Не удалось прочитать содержимое файла");
            }
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        if self.confirm_delete {
            egui::Window::new("Подтверждение")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("Переместить {} файлов в корзину?", self.selected.len()));
                    ui.horizontal(|ui| {
                        if ui.button("Да").clicked() {
                            self.delete_selected();
                            self.confirm_delete = false;
                        }
                        if ui.button("Отмена").clicked() {
                            self.confirm_delete = false;
                        }
                    });
                });
        } else if self.confirm_archive {
            egui::Window::new("Подтверждение")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
                    ui.label(format!("Архивировать {} файлов?", self.selected.len()));
                    ui.horizontal(|ui| {
                        if ui.button("Да").clicked() {
                            self.archive_selected();
                            self.confirm_archive = false;
                        }
                        if ui.button("Отмена").clicked() {
                            self.confirm_archive = false;
                        }
                    });
                });
        }
    }

    fn ensure_row_heights(&mut self, ui: &egui::Ui, name_w: f32, path_w: f32) {
        let key = (name_w.round() as i32, path_w.round() as i32);
        if self.heights_key == Some(key) && self.row_heights.len() == self.found_entries.len() {
            return;
        }

        let font = egui::TextStyle::Body.resolve(ui.style());
        let color = ui.visuals().text_color();
        let min_h = ui.text_style_height(&egui::TextStyle::Body);
        let measure = |text: &str, width: f32| {
            ui.painter().layout(text.to_owned(), font.clone(), color, width.max(20.0)).size().y
        };

        self.row_heights = self
            .found_entries
            .iter()
            .map(|d| {
                let n = measure(&d.file.name, name_w - CELL_SAFETY);
                let p = measure(&d.file.path.display().to_string(), path_w - CELL_SAFETY);
                n.max(p).max(min_h) + ROW_PAD_Y
            })
            .collect();
        self.heights_key = Some(key);
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.show(ui);
    }
}

fn show_in_folder(path: &Path) -> Result<(), String> {
    if opener::reveal(path).is_ok() {
        return Ok(());
    }
    match path.parent() {
        Some(dir) => opener::open(dir).map_err(|e| e.to_string()),
        None => Err("у файла нет родительской папки".to_owned()),
    }
}

struct ArchiveReport {
    archived: HashSet<PathBuf>,
    failed: usize,
}

fn write_archive<'a>(
    paths: impl IntoIterator<Item = &'a PathBuf>,
    archive_path: &Path,
) -> Result<ArchiveReport, String> {
    let file = File::create(archive_path).map_err(|e| format!("Не удалось создать архив: {e}"))?;
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);

    let mut paths: Vec<&PathBuf> = paths.into_iter().collect();
    paths.sort();

    let mut archived = HashSet::<PathBuf>::new();
    let mut used_names = HashSet::<String>::new();
    let mut failed = 0usize;

    for path in paths {
        let base = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
        let mut unique = base.to_string();
        let mut counter = 1u32;
        while !used_names.insert(unique.clone()) {
            unique = format!("{counter}_{base}");
            counter += 1;
        }

        let Ok(data) = std::fs::read(path) else {
            used_names.remove(&unique);
            failed += 1;
            continue;
        };

        let result = zip
            .start_file(&unique, options)
            .and_then(|_| zip.write_all(&data).map_err(zip::result::ZipError::Io));

        match result {
            Ok(()) => {
                archived.insert(path.clone());
            }
            Err(_) => {
                used_names.remove(&unique);
                failed += 1;
            }
        }
    }

    zip.finish().map_err(|e| format!("Не удалось завершить архив: {e}"))?;
    Ok(ArchiveReport { archived, failed })
}

fn fmt_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["Б", "КБ", "МБ", "ГБ"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} Б") } else { format!("{v:.1} {}", UNITS[i]) }
}

fn run(renderer: eframe::Renderer) -> eframe::Result {
    let options = eframe::NativeOptions {
        renderer,
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1400.0, 850.0])
            .with_min_inner_size([900.0, 500.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Чистильщик дубликатов",
        options,
        Box::new(|_cc| Ok(Box::new(App::default()))),
    )
}

fn show_error(text: &str) {
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title("Чистильщик дубликатов")
        .set_description(text)
        .show();
}

fn main() -> eframe::Result {
    if std::env::args().any(|a| a == "--wgpu") {
        std::panic::set_hook(Box::new(|info| {
            show_error(&format!("Критическая ошибка:\n{info}"));
        }));
        let result = run(eframe::Renderer::Wgpu);
        if let Err(e) = &result {
            show_error(&format!("Не удалось инициализировать графику.\n\n{e}"));
        }
        return result;
    }

    let glow = std::panic::catch_unwind(|| run(eframe::Renderer::Glow));
    let glow_error = match glow {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(e)) => e.to_string(),
        Err(_) => "паника при создании OpenGL-контекста".to_owned(),
    };

    match std::env::current_exe().and_then(|exe| std::process::Command::new(exe).arg("--wgpu").status()) {
        Ok(_) => Ok(()),
        Err(e) => {
            show_error(&format!(
                "Не удалось инициализировать графику.\n\nOpenGL: {glow_error}\nПерезапуск: {e}"
            ));
            Ok(())
        }
    }
}
