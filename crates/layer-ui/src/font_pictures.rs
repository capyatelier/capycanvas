use crate::{font_files::{LibraryFonts, RowFonts}, fonts::{FontPick, FontShelf, FontWords, ready_made_words}};
use layer_core::authored::{Affine64, text::{CoverageRef, Frame, OutlineSegment, ResultDraw, Story, TextResult, WritingMode}, vector::FillRule};
use layer_text::{ComposeInput, Composer, Outcome, Proposal, ProposalMedia, Work};
use std::sync::Arc;
use zeno::{Command, Fill, Mask, Point};

pub const FONT_PICTURE_HEIGHT: f32 = 36.;
pub const FONT_PICTURE_SCALE: f32 = 2.;
pub const READY_MADE_WIDTH: f32 = 300.;
const BASELINE: f64 = 0.74;
const SMALLEST: f64 = 0.7;
const LIGHTEST_SHADE: f64 = 0.25;
const SAMPLES: u32 = 4;

#[derive(Clone, Debug, PartialEq)]
pub struct FontPicture { pub extent: [u32; 2], pub alpha: Vec<u8> }

#[derive(Clone, Debug, PartialEq)]
pub enum FontPictureReply { Ready(FontPicture), WaitsForFonts, Nothing }

struct Picture { media: ProposalMedia, place: Affine64 }

impl Picture {
    fn all(draws: &[ResultDraw], media: &[ProposalMedia]) -> Vec<Self> {
        draws.iter().flat_map(|draw| match draw {
            ResultDraw::Image { media_key, transform, .. } => media.get(*media_key as usize).map(|media| Self { media: media.clone(), place: *transform }).into_iter().collect(),
            ResultDraw::Group { children, .. } => Self::all(children, media),
            ResultDraw::Shape { .. } => Vec::new(),
        }).collect()
    }
    fn bounds(&self) -> [f64; 4] {
        let [min, max] = self.place.bounds([self.media.width, self.media.height]);
        [min[0], min[1], max[0], max[1]]
    }
    fn shade(&self, [x, y]: [f64; 2]) -> f64 {
        if x < 0. || y < 0. || x >= f64::from(self.media.width) || y >= f64::from(self.media.height) { return 0.; }
        let at = (y as usize * self.media.width as usize + x as usize) * 4;
        let [red, green, blue, alpha] = [0, 1, 2, 3].map(|part| f64::from(self.media.rgba8[at + part]) / 255.);
        alpha * (1. - (1. - LIGHTEST_SHADE) * (0.299 * red + 0.587 * green + 0.114 * blue))
    }
    fn draw(&self, to_row: Affine64, width: u32, alpha: &mut [u8]) {
        let placed = to_row.compose(self.place);
        let Some(from_row) = placed.inverse() else { return };
        let [min, max] = placed.bounds([self.media.width, self.media.height]);
        let middle = |pixel: u32, sample: u32| f64::from(pixel) + (f64::from(sample) + 0.5) / f64::from(SAMPLES);
        for y in min[1] as u32..(max[1].ceil() as u32).min(alpha.len() as u32 / width) {
            for x in min[0] as u32..(max[0].ceil() as u32).min(width) {
                let total: f64 = (0..SAMPLES * SAMPLES).map(|sample| self.shade(from_row.map([middle(x, sample % SAMPLES), middle(y, sample / SAMPLES)]))).sum();
                let value = &mut alpha[(y * width + x) as usize];
                *value = ((total / f64::from(SAMPLES * SAMPLES) * 255.).round() as u8).max(*value);
            }
        }
    }
}

struct Letters { paths: [(Fill, Vec<Command>); 2], pictures: Vec<Picture>, bounds: [f64; 4], baseline: f64 }

impl Letters {
    fn of(Proposal { result, media, .. }: &Proposal) -> Option<Self> {
        let mut paths = [(Fill::NonZero, Vec::new()), (Fill::EvenOdd, Vec::new())];
        for shape in &result.playback.silhouette {
            let CoverageRef::Instance(index) = *shape else { continue };
            let instance = result.playback.instances.get(index as usize)?;
            let outline = result.playback.outlines.get(instance.outline as usize)?;
            let at = |p: [f32; 2]| {
                let [x, y] = instance.transform.map(p.map(f64::from));
                Point::new(x as f32, y as f32)
            };
            let commands = &mut paths[usize::from(outline.rule == FillRule::EvenOdd)].1;
            for contour in outline.contours.iter() {
                commands.push(Command::MoveTo(at(contour.start)));
                commands.extend(contour.segments.iter().map(|segment| match *segment {
                    OutlineSegment::Line(to) => Command::LineTo(at(to)),
                    OutlineSegment::Cubic(one, two, to) => Command::CurveTo(at(one), at(two), at(to)),
                }));
                commands.push(Command::Close);
            }
        }
        let pictures = Picture::all(&result.playback.ink, media);
        let bounds = paths.iter().filter(|(_, commands)| !commands.is_empty()).map(|(fill, commands)| zeno::bounds(commands.as_slice(), *fill, None))
            .map(|bounds| [bounds.min.x, bounds.min.y, bounds.max.x, bounds.max.y].map(f64::from))
            .chain(pictures.iter().map(Picture::bounds))
            .reduce(|one, two| [one[0].min(two[0]), one[1].min(two[1]), one[2].max(two[2]), one[3].max(two[3])])?;
        (bounds[2] > bounds[0] && bounds[3] > bounds[1]).then_some(Self { paths, pictures, bounds, baseline: result.fragments.first()?.origin[1] })
    }
    fn width(&self) -> f64 { self.bounds[2] - self.bounds[0] }
    fn draw(self, room: f64) -> FontPicture {
        let height = f64::from(FONT_PICTURE_HEIGHT * FONT_PICTURE_SCALE);
        let [left, top, right, bottom] = self.bounds;
        let scale = (room / (right - left)).min(height / (bottom - top)).min(1.);
        let down = (height * BASELINE - self.baseline * scale).max(-top * scale).min(height - bottom * scale);
        let extent = [((right - left) * scale).ceil() as u32 + 1, height as u32];
        let place = zeno::Transform::scale(scale as f32, scale as f32).then_translate((-left * scale) as f32, down as f32);
        let mut alpha = vec![0; (extent[0] * extent[1]) as usize];
        for (fill, commands) in self.paths.iter().filter(|(_, commands)| !commands.is_empty()) {
            let (drawn, _) = Mask::new(commands.as_slice()).style(*fill).transform(Some(place)).size(extent[0], extent[1]).render();
            for (value, drawn) in alpha.iter_mut().zip(drawn) { *value = drawn.max(*value); }
        }
        let to_row = Affine64([scale, 0., 0., scale, -left * scale, down]);
        for picture in &self.pictures { picture.draw(to_row, extent[0], &mut alpha); }
        FontPicture { extent, alpha }
    }
}

pub fn draw_font_picture(story: &Arc<Story>, width: f32, fonts: &LibraryFonts) -> FontPictureReply {
    let mut composer = Composer::new();
    let mut lay_out = |story: Arc<Story>| match composer.compose(&ComposeInput::new(story, Arc::new(Frame::point())), &RowFonts(fonts), &mut Work::default()) {
        Outcome::Ready(proposal) => Ok(proposal),
        Outcome::NeedAssets(_) => Err(FontPictureReply::WaitsForFonts),
        Outcome::NeedChoice(_) | Outcome::Cancelled | Outcome::Failed(_) => Err(FontPictureReply::Nothing),
    };
    let room = f64::from(width * FONT_PICTURE_SCALE);
    let mut draw = || {
        let whole = lay_out(story.clone())?;
        let letters = Letters::of(&whole).ok_or(FontPictureReply::Nothing)?;
        let Some(short) = (letters.width() * SMALLEST > room).then(|| shortened(story, &whole.result, room / SMALLEST)).flatten() else { return Ok(letters.draw(room)) };
        Ok(Letters::of(&*lay_out(Arc::new(short))?).unwrap_or(letters).draw(room))
    };
    draw().map_or_else(|reply| reply, FontPictureReply::Ready)
}

fn shortened(story: &Story, whole: &TextResult, room: f64) -> Option<Story> {
    let size = story.chars.first()?.size?;
    let mut clusters: Vec<_> = whole.clusters.iter().map(|cluster| (cluster.source.base.start as usize, cluster.advance[0].abs())).collect();
    clusters.sort_by_key(|(start, _)| *start);
    let mut used = size;
    let fitting = clusters.iter().take_while(|(_, advance)| { used += advance; used <= room }).count();
    let limit = clusters.get(fitting)?.0;
    let joins = |at: usize| {
        let spaced = |letter: Option<char>| letter.is_none_or(|letter| letter.is_whitespace() || letter.is_ascii_punctuation() || (0x0E00..=0x0EFF).contains(&u32::from(letter)) || u32::from(letter) >= 0x2E80 && !(0xAC00..=0xD7AF).contains(&u32::from(letter)));
        !spaced(story.text[at..].chars().next()) && !spaced(story.text[..at].chars().next_back())
    };
    let cut = clusters[..=fitting].iter().rev().map(|(start, _)| *start).find(|&at| at > 0 && !joins(at)).unwrap_or(limit);
    let text = format!("{}…", story.text[..cut].trim_end());
    Story::plain(&text, story.fonts.first()?.clone(), story.chars.first()?.clone(), story.paragraphs.first()?.clone(), WritingMode::HorizontalTb).ok()
}

pub fn ready_made_story(font: &str) -> Option<Arc<Story>> {
    let mut shelf = FontShelf::default();
    shelf.open(FontWords { text: ready_made_words(font), typed: true, ..FontWords::default() });
    shelf.sample(&FontPick::plain(font))
}

#[cfg(test)]
#[path = "font_pictures_tests.rs"]
mod tests;
