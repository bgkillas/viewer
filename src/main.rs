use eframe::Frame;
use egui::{
    CentralPanel, Color32, CursorIcon, FontData, FontDefinitions, FontFamily, FontId, Key, Painter,
    Pos2, Rect, TextureHandle, TextureOptions, Ui, Vec2, ViewportBuilder, pos2,
};
use eyre::{ContextCompat, eyre};
use image::{ImageReader, RgbImage};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::env::{args, home_dir};
use std::fmt::{Display, Formatter};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread::{JoinHandle, spawn};
const CHUNK: u32 = 8192;
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder {
            fullscreen: Some(true),
            ..Default::default()
        },
        ..Default::default()
    };
    eframe::run_native(
        "viewer",
        options,
        Box::new(|cc| {
            let mut fonts = FontDefinitions::default();
            fonts.font_data.clear();
            fonts
                .families
                .get_mut(&FontFamily::Monospace)
                .unwrap()
                .clear();
            fonts.font_data.insert(
                "terminus".to_owned(),
                Arc::from(FontData::from_static(include_bytes!(
                    "/usr/share/fonts/TTF/TerminessNerdFontMono-Regular.ttf"
                ))),
            );
            fonts
                .families
                .get_mut(&FontFamily::Monospace)
                .unwrap()
                .insert(0, "terminus".to_owned());
            cc.egui_ctx.set_fonts(fonts);
            Ok(Box::new(App::new()?))
        }),
    )
}
#[derive(PartialEq, Clone, Debug)]
struct Chapter {
    major: usize,
    minor: Option<usize>,
}
impl PartialOrd for Chapter {
    fn partial_cmp(&self, other: &Chapter) -> Option<Ordering> {
        match self.major.cmp(&other.major) {
            Ordering::Equal => match (self.minor, other.minor) {
                (Some(a), Some(b)) => a.partial_cmp(&b),
                (Some(_), None) => Some(Ordering::Greater),
                (None, Some(_)) => Some(Ordering::Less),
                (None, None) => Some(Ordering::Equal),
            },
            Ordering::Greater => Some(Ordering::Greater),
            Ordering::Less => Some(Ordering::Less),
        }
    }
}
impl Display for Chapter {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:04}{}", self.major, self.minor.unwrap_or(0))
    }
}

#[derive(PartialEq, Clone, Debug)]
struct Page {
    chapter: Chapter,
    page: Option<usize>,
}

impl PartialOrd for Page {
    fn partial_cmp(&self, other: &Page) -> Option<Ordering> {
        match self.chapter.partial_cmp(&other.chapter).unwrap() {
            Ordering::Equal => match (self.page, other.page) {
                (Some(a), Some(b)) => a.partial_cmp(&b),
                (Some(_), None) => Some(Ordering::Greater),
                (None, Some(_)) => Some(Ordering::Less),
                (None, None) => Some(Ordering::Equal),
            },
            Ordering::Greater => Some(Ordering::Greater),
            Ordering::Less => Some(Ordering::Less),
        }
    }
}
impl Display for Page {
    fn fmt(&self, f: &mut Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}{}",
            self.chapter,
            self.page.map(|p| format!("-{:03}", p)).unwrap_or_default()
        )
    }
}

impl Page {
    fn parse(raw: &str, is_list: bool) -> eyre::Result<Self> {
        let chars = raw.chars();
        let major = chars.clone().take(4).collect::<String>().parse::<usize>()?;
        let minor = chars
            .clone()
            .skip(4)
            .take(1)
            .collect::<String>()
            .parse::<usize>()?;
        let minor = if minor == 0 { None } else { Some(minor) };
        let chapter = Chapter { major, minor };
        let page = if is_list {
            None
        } else {
            Some(chars.skip(6).collect::<String>().parse::<usize>()?)
        };
        Ok(Page { chapter, page })
    }
}

enum Textures {
    Some(Vec<TextureHandle>),
    One(TextureHandle),
}

struct App {
    li: PathBuf,
    data: PathBuf,
    name: String,
    image_path: PathBuf,
    images: HashMap<usize, Textures>,
    image_tasks: HashMap<usize, JoinHandle<eyre::Result<Vec<egui::ColorImage>>>>,
    pages: Vec<Page>,
    current: usize,
    is_list: bool,
    x: f32,
    y: f32,
    zoom: f32,
    dont_save: bool,
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut Frame) {
        CentralPanel::default()
            .frame(egui::Frame::default().fill(Color32::from_rgb(0, 0, 0)))
            .show(ui, |ui| self.main(ui).unwrap());
    }
}
fn get_next(li: &Path, p: &Path, m: &Path) -> eyre::Result<String> {
    let str = fs::read_to_string(li)?;
    let mut lines = str.lines().map(|s| s.to_string()).collect::<Vec<String>>();
    let mut modified = false;
    for (i, line) in str.clone().lines().enumerate() {
        let Some(oline) = line.strip_prefix("  ") else {
            continue;
        };
        if oline.starts_with('#') {
            continue;
        }
        let (line, _) = oline.split_once('@').unwrap_or((oline, ""));
        let Ok(dir) = fs::read_dir(m.join(line)) else {
            continue;
        };
        let Some(Ok(last)) = dir.last() else {
            continue;
        };
        let last = last.file_name();
        let val = fs::read_to_string(p.join(line))?;
        let page = Page::parse(&val, !val.contains('-'))?;
        let new_val = last.to_str().unwrap();
        let new_page = Page::parse(new_val, !new_val.contains('-'))?;
        if new_page <= page {
            continue;
        }
        let Ok(dir) = fs::read_dir(m.join(line)) else {
            continue;
        };
        for entry in dir {
            let entry = entry?.file_name();
            let entry = entry.to_str().unwrap();
            let next_page = Page::parse(entry, !entry.contains('-'))?;
            if next_page > page {
                modified = true;
                fs::write(p.join(line), entry)?;
                lines.remove(i);
                lines.insert(0, oline.to_string());
                break;
            }
        }
    }
    let first = lines[0].clone();
    if modified {
        fs::write(li, lines.join("\n"))?;
    }
    if first.starts_with("  ") {
        Err(eyre!("no manga"))
    } else {
        let line = first.strip_prefix(' ').unwrap_or(&first);
        let (line, _) = line.split_once('@').unwrap_or((line, ""));
        Ok(line.to_string())
    }
}
impl App {
    fn pop_manga(&self) -> eyre::Result<()> {
        let str = fs::read_to_string(&self.li)?;
        let mut lines = str.lines().map(|s| s.to_string()).collect::<Vec<String>>();
        let first = lines.remove(0);
        let first = first.trim();
        if first.split_once('@').unwrap_or((first, "")).0 != self.name {
            return Err(eyre!("names wrong"));
        }
        let pos = lines.iter().position(|l| l.starts_with("  ")).unwrap();
        lines.insert(pos, format!("  {first}"));
        fs::write(&self.li, lines.join("\n"))?;
        fs::remove_dir_all(&self.image_path)?;
        Ok(())
    }
    fn new() -> eyre::Result<Self> {
        let args = args().collect::<Vec<String>>();
        let home_path = home_dir().unwrap().into_os_string();
        let home = home_path.to_str().unwrap();
        let p1 = args
            .iter()
            .find_map(|l| {
                if l.contains("--list=") {
                    Some(l.chars().skip(7).collect::<String>())
                } else {
                    None
                }
            })
            .unwrap_or(format!("{home}/.li"));
        let p1 = Path::new(&p1);
        let p2 = args
            .iter()
            .find_map(|l| {
                if l.contains("--pages=") {
                    Some(l.chars().skip(8).collect::<String>())
                } else {
                    None
                }
            })
            .unwrap_or(format!("{home}/.p/"));
        let p2 = Path::new(&p2);
        let p3 = args
            .iter()
            .find_map(|l| {
                if l.contains("--save=") {
                    Some(l.chars().skip(7).collect::<String>())
                } else {
                    None
                }
            })
            .unwrap_or(format!("{home}/.m/"));
        let p3 = Path::new(&p3);
        let name = get_next(p1, p2, p3)?;
        let data = p2.join(&name);
        let image_path = p3.join(&name);
        if !fs::exists(&data)? || !fs::exists(&image_path)? {
            Err(eyre!("bad paths"))
        } else {
            let raw = fs::read_to_string(&data)?.trim().to_string();
            let is_list = !raw.contains('-');
            let current = Page::parse(&raw, is_list)?;
            let images = Default::default();
            let mut pages = Vec::new();
            for p in fs::read_dir(&image_path)? {
                pages.push(Page::parse(
                    p?.path().file_name().unwrap().to_str().unwrap(),
                    is_list,
                )?)
            }
            pages.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let current = pages
                .iter()
                .position(|p| p == &current)
                .wrap_err("page not found")?;
            Ok(App {
                li: p1.to_path_buf(),
                name,
                images,
                image_path,
                data,
                is_list,
                pages,
                current,
                image_tasks: Default::default(),
                dont_save: false,
                x: 0.0,
                y: 0.0,
                zoom: 1.0,
            })
        }
    }
    fn get_path(&self, page: &Page) -> PathBuf {
        self.image_path.join(page.to_string())
    }
    fn get_img(&mut self, ui: &mut Ui, num: usize) -> eyre::Result<()> {
        let p = &self.pages[num];
        let mut img = ImageReader::open(self.get_path(p))?.with_guessed_format()?;
        img.no_limits();
        let img = img.decode()?.to_rgb8();
        let (width, height) = img.dimensions();
        let samples = img.into_flat_samples();
        if height > CHUNK {
            let mut texs = Vec::new();
            for (i, start_y) in (0..height).step_by(CHUNK as usize).enumerate() {
                let actual_height = (start_y + CHUNK).min(height) - start_y;
                let color_image = egui::ColorImage::from_rgb(
                    [width as usize, actual_height as usize],
                    &samples.as_slice()[width as usize * CHUNK as usize * i * 3
                        ..(width as usize * CHUNK as usize * (i + 1) * 3)
                            .min((width * height * 3) as usize)],
                );
                let tex = ui.ctx().load_texture(
                    format!("{}_{}", p, i),
                    color_image,
                    TextureOptions::LINEAR,
                );
                texs.push(tex);
            }
            self.images.insert(num, Textures::Some(texs));
        } else {
            let color_image =
                egui::ColorImage::from_rgb([width as usize, height as usize], samples.as_slice());
            let tex = ui
                .ctx()
                .load_texture(p.to_string(), color_image, TextureOptions::LINEAR);
            self.images.insert(num, Textures::One(tex));
        }
        Ok(())
    }
    fn insert_images(&mut self, ui: &mut egui::Ui, num: usize, mut images: Vec<egui::ColorImage>) {
        if images.len() == 1 {
            let color_image = images.remove(0);
            let tex = ui.ctx().load_texture(
                self.pages[num].to_string(),
                color_image,
                TextureOptions::LINEAR,
            );
            self.images.insert(num, Textures::One(tex));
        } else {
            let mut texs = Vec::new();
            for color_image in images {
                let tex = ui.ctx().load_texture(
                    self.pages[num].to_string(),
                    color_image,
                    TextureOptions::LINEAR,
                );
                texs.push(tex);
            }
            self.images.insert(num, Textures::Some(texs));
        }
    }
    fn update_cache(&mut self, ui: &mut egui::Ui) -> eyre::Result<()> {
        let range = self.current.saturating_sub(2)..(self.current + 3).min(self.pages.len());
        let mut to_remove = Vec::new();
        for (i, t) in &self.images {
            if !range.contains(i) {
                to_remove.push(*i);
                match t {
                    Textures::One(_) => ui.forget_image(&self.pages[*i].to_string()),
                    Textures::Some(l) => {
                        let p = self.pages[*i].to_string();
                        for i in 0..l.len() {
                            ui.forget_image(&format!("{}_{}", p, i));
                        }
                    }
                }
            }
        }
        for i in to_remove {
            self.images.remove(&i);
        }
        let mut to_remove = Vec::new();
        for i in self.image_tasks.keys() {
            if !range.contains(i) {
                to_remove.push(*i);
            }
        }
        for i in to_remove {
            if let Some(t) = self.image_tasks.remove(&i) {
                t.join().unwrap()?;
            }
        }
        for i in range {
            if !self.images.contains_key(&i) {
                if i == self.current {
                    if let Some(task) = self.image_tasks.remove(&i) {
                        self.insert_images(ui, i, task.join().unwrap()?)
                    } else {
                        self.get_img(ui, i)?;
                    }
                } else if let Entry::Vacant(e) = self.image_tasks.entry(i) {
                    let page = self.pages[i].clone();
                    let image_path = self.image_path.clone();
                    e.insert(spawn(move || get_imgs(page, image_path)));
                }
            }
        }
        Ok(())
    }
    fn save_path(&self) -> eyre::Result<()> {
        Ok(fs::write(
            &self.data,
            self.pages[self.current].to_string().as_bytes(),
        )?)
    }
    fn display(&self, image: &TextureHandle, painter: &Painter, window: Rect) {
        let size = image.resolution();
        let scale = if !self.is_list {
            window.height() / size[1] as f32
        } else {
            1.0
        };
        let rect = Rect::from_min_size(
            Pos2::new(
                window.width() / 2.0 - size[0] as f32 / 2.0 * scale * self.zoom
                    + self.x * self.zoom,
                self.y * self.zoom,
            ),
            Vec2::new(
                size[0] as f32 * scale * self.zoom,
                size[1] as f32 * scale * self.zoom,
            ),
        );
        painter.image(
            image.id(),
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    fn main(&mut self, ui: &mut Ui) -> eyre::Result<()> {
        ui.set_cursor_icon(CursorIcon::None);
        ui.input(|i| {
            if i.viewport().close_requested()
                && self.current == self.pages.len() - 1
                && if self.is_list {
                    self.percent() > 90
                } else {
                    true
                }
            {
                self.pop_manga()?;
            }
            if i.key_pressed(Key::Z) {
                if self.current > 0 {
                    (self.x, self.y, self.zoom) = (0.0, 0.0, 1.0);
                    self.current -= 1;
                    self.save_path()
                } else {
                    Ok(())
                }
            } else if i.key_pressed(Key::C) {
                if self.current + 1 < self.pages.len() {
                    (self.x, self.y, self.zoom) = (0.0, 0.0, 1.0);
                    self.current += 1;
                    self.save_path()
                } else {
                    Ok(())
                }
            } else if i.key_pressed(Key::N) {
                self.x = 0.0;
                self.y = 0.0;
                Ok(())
            } else if i.key_pressed(Key::M) {
                self.x = 0.0;
                self.y = i.content_rect().height() / self.zoom - self.height() as f32;
                Ok(())
            } else {
                if i.key_pressed(Key::A) {
                    self.x += 64.0 / self.zoom
                }
                if i.key_pressed(Key::D) {
                    self.x -= 64.0 / self.zoom
                }
                if i.key_pressed(Key::W) {
                    self.y += 64.0 / self.zoom
                }
                if i.key_pressed(Key::S) {
                    self.y -= 64.0 / self.zoom
                }
                if i.key_pressed(Key::Q) {
                    self.zoom /= 1.5
                }
                if i.key_pressed(Key::E) {
                    self.zoom *= 1.5
                }
                Ok(())
            }
        })?;
        self.update_cache(ui)?;
        let painter = ui.painter();
        let window = ui.input(|i| i.content_rect());
        match self.images.get(&self.current).unwrap() {
            Textures::One(image) => self.display(image, painter, window),
            Textures::Some(l) => {
                for image in l {
                    self.display(image, painter, window);
                    self.y += CHUNK as f32;
                }
                self.y -= (CHUNK as usize * l.len()) as f32
            }
        }
        let rect = ui.max_rect();
        let bottom_left = Rect::from_min_size(
            rect.left_bottom() - egui::vec2(0.0, 48.0),
            egui::vec2(rect.width(), 48.0),
        );
        ui.painter().text(
            bottom_left.left_bottom(),
            egui::Align2::LEFT_BOTTOM,
            if self.is_list {
                let p = self.percent();
                if p > 90 && self.current == self.pages.len() - 1 && !self.dont_save {
                    self.dont_save = true;
                    self.save_path()?;
                }
                format!(
                    "{:03}\n{}/{}",
                    p,
                    self.pages[self.current],
                    self.pages.last().unwrap()
                )
            } else {
                format!(
                    "{}/{}\n{}/{}\n{:03}/{:03}",
                    self.current + 1,
                    self.pages.len(),
                    self.pages[self.current].chapter,
                    self.pages.last().unwrap().chapter,
                    self.pages[self.current].page.unwrap(),
                    self.pages
                        .iter()
                        .rfind(|p| p.chapter == self.pages[self.current].chapter)
                        .unwrap()
                        .page
                        .unwrap()
                )
            },
            FontId::monospace(32.0),
            Color32::WHITE,
        );

        Ok(())
    }
    fn height(&self) -> usize {
        match self.images.get(&self.current).unwrap() {
            Textures::One(tex) => tex.resolution()[1],
            Textures::Some(tex) => {
                tex.last().unwrap().resolution()[1] + CHUNK as usize * (tex.len() - 1)
            }
        }
    }
    fn percent(&self) -> usize {
        ((-self.y) as usize * 100) / self.height()
    }
}
fn get_imgs(p: Page, image_path: PathBuf) -> eyre::Result<Vec<egui::ColorImage>> {
    let mut img = ImageReader::open(image_path.join(p.to_string()))?.with_guessed_format()?;
    img.no_limits();
    let img = img.decode()?.to_rgb8();
    let (width, height) = img.dimensions();
    if height > CHUNK {
        let mut texs = Vec::new();
        for start_y in (0..height).step_by(CHUNK as usize) {
            let actual_height = (start_y + CHUNK).min(height) - start_y;
            let img =
                RgbImage::from_fn(width, actual_height, |x, y| *img.get_pixel(x, start_y + y));
            texs.push(egui::ColorImage::from_rgb(
                [img.width() as usize, img.height() as usize],
                img.as_flat_samples().as_slice(),
            ))
        }
        Ok(texs)
    } else {
        Ok(vec![egui::ColorImage::from_rgb(
            [width as usize, height as usize],
            img.as_flat_samples().as_slice(),
        )])
    }
}
