//! Formatted view for Markdown files: headings, bold, italic, code, lists, quotes, tables, links.
//! It is a view; clicking a paragraph switches back to plain text with the caret on that line.

use eframe::egui::{self, Color32, FontFamily, FontId, RichText, Sense, Stroke, Ui, vec2};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Debug)]
enum Span {
    Text { text: String, bold: bool, italic: bool, strike: bool, code: bool, link: Option<String> },
    Break,
}

#[derive(Clone, Debug)]
enum Block {
    Heading(u8, Vec<Span>),
    Para(Vec<Span>),
    Item { depth: usize, marker: Marker, spans: Vec<Span> },
    Quote(usize, Vec<Span>),
    Code(String),
    Rule,
    Table { head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>> },
}

#[derive(Clone, Copy, Debug)]
enum Marker {
    Bullet,
    Number(u64),
    Task(bool),
}

/// Parsed document, kept until the text changes.
pub struct Rendered {
    pub key: (u64, u64),
    blocks: Vec<(usize, Block)>, // (source byte offset, block)
}

#[derive(Clone, Copy)]
pub struct Colors {
    pub text: Color32,
    pub weak: Color32,
    pub accent: Color32,
    pub code_bg: Color32,
    /// the `bold` font family is loaded
    pub bold: bool,
}

pub fn parse(src: &str, key: (u64, u64)) -> Rendered {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    let mut blocks: Vec<(usize, Block)> = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let (mut bold, mut italic, mut strike) = (0, 0, 0);
    let mut link: Option<String> = None;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut quote = 0usize;
    let mut item_marker: Option<Marker> = None;
    let mut block_start = 0usize;
    let mut code: Option<String> = None;
    let mut table: Option<(Vec<Vec<Span>>, Vec<Vec<Vec<Span>>>, bool)> = None; // head, rows, in_head
    let mut row: Vec<Vec<Span>> = Vec::new();
    let mut heading: Option<u8> = None;
    let mut image_alt = false;

    let flush = |blocks: &mut Vec<(usize, Block)>, spans: &mut Vec<Span>, start: usize, quote: usize, item: &mut Option<Marker>, depth: usize| {
        if let Some(m) = item.take() {
            blocks.push((start, Block::Item { depth, marker: m, spans: std::mem::take(spans) }));
        } else if !spans.is_empty() {
            if quote > 0 {
                blocks.push((start, Block::Quote(quote, std::mem::take(spans))));
            } else {
                blocks.push((start, Block::Para(std::mem::take(spans))));
            }
        }
    };

    for (ev, range) in Parser::new_ext(src, opts).into_offset_iter() {
        match ev {
            Event::Start(t) => match t {
                Tag::Paragraph => {
                    if item_marker.is_none() {
                        block_start = range.start;
                    }
                }
                Tag::Heading { level, .. } => {
                    block_start = range.start;
                    heading = Some(match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    });
                }
                Tag::BlockQuote(_) => quote += 1,
                Tag::CodeBlock(_) => {
                    block_start = range.start;
                    code = Some(String::new());
                }
                Tag::List(start) => {
                    // an item's own text comes before its sub-list
                    let d = list_stack.len();
                    flush(&mut blocks, &mut spans, block_start, quote, &mut item_marker, d.saturating_sub(1));
                    list_stack.push(start);
                }
                Tag::Item => {
                    let d = list_stack.len();
                    flush(&mut blocks, &mut spans, block_start, quote, &mut item_marker, d.saturating_sub(1));
                    block_start = range.start;
                    item_marker = Some(match list_stack.last_mut() {
                        Some(Some(n)) => {
                            let m = Marker::Number(*n);
                            *n += 1;
                            m
                        }
                        _ => Marker::Bullet,
                    });
                }
                Tag::Table(_) => {
                    block_start = range.start;
                    table = Some((Vec::new(), Vec::new(), false));
                }
                Tag::TableHead => {
                    if let Some(t) = &mut table {
                        t.2 = true;
                    }
                    row.clear();
                }
                Tag::TableRow => row.clear(),
                Tag::TableCell => spans.clear(),
                Tag::Emphasis => italic += 1,
                Tag::Strong => bold += 1,
                Tag::Strikethrough => strike += 1,
                Tag::Link { dest_url, .. } => link = Some(dest_url.to_string()),
                Tag::Image { .. } => {
                    image_alt = true;
                    spans.push(Span::Text { text: "[picture: ".into(), bold: false, italic: true, strike: false, code: false, link: None });
                }
                _ => {}
            },
            Event::End(t) => match t {
                TagEnd::Paragraph => {
                    if item_marker.is_none() {
                        let d = list_stack.len();
                        flush(&mut blocks, &mut spans, block_start, quote, &mut item_marker, d);
                    } else {
                        spans.push(Span::Break);
                    }
                }
                TagEnd::Heading(_) => {
                    blocks.push((block_start, Block::Heading(heading.take().unwrap_or(1), std::mem::take(&mut spans))));
                }
                TagEnd::BlockQuote(_) => quote = quote.saturating_sub(1),
                TagEnd::CodeBlock => {
                    let c = code.take().unwrap_or_default();
                    blocks.push((block_start, Block::Code(c.trim_end_matches('\n').to_string())));
                }
                TagEnd::Item => {
                    while matches!(spans.last(), Some(Span::Break)) {
                        spans.pop();
                    }
                    let d = list_stack.len();
                    flush(&mut blocks, &mut spans, block_start, quote, &mut item_marker, d.saturating_sub(1));
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                }
                TagEnd::TableCell => row.push(std::mem::take(&mut spans)),
                TagEnd::TableHead => {
                    if let Some(t) = &mut table {
                        t.0 = std::mem::take(&mut row);
                        t.2 = false;
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = &mut table {
                        t.1.push(std::mem::take(&mut row));
                    }
                }
                TagEnd::Table => {
                    if let Some((head, rows, _)) = table.take() {
                        blocks.push((block_start, Block::Table { head, rows }));
                    }
                }
                TagEnd::Emphasis => italic -= 1,
                TagEnd::Strong => bold -= 1,
                TagEnd::Strikethrough => strike -= 1,
                TagEnd::Link => link = None,
                TagEnd::Image => {
                    image_alt = false;
                    spans.push(Span::Text { text: "]".into(), bold: false, italic: true, strike: false, code: false, link: None });
                }
                _ => {}
            },
            Event::Text(t) => {
                if let Some(c) = &mut code {
                    c.push_str(&t);
                } else {
                    spans.push(Span::Text { text: t.to_string(), bold: bold > 0, italic: italic > 0 || image_alt, strike: strike > 0, code: false, link: link.clone() });
                }
            }
            Event::Code(t) => spans.push(Span::Text { text: t.to_string(), bold: false, italic: false, strike: false, code: true, link: link.clone() }),
            Event::SoftBreak => spans.push(Span::Text { text: " ".into(), bold: false, italic: false, strike: false, code: false, link: None }),
            Event::HardBreak => spans.push(Span::Break),
            Event::Rule => blocks.push((range.start, Block::Rule)),
            Event::TaskListMarker(done) => {
                if item_marker.is_some() {
                    item_marker = Some(Marker::Task(done));
                }
            }
            Event::Html(h) | Event::InlineHtml(h) => {
                if code.is_none() {
                    spans.push(Span::Text { text: h.to_string(), bold: false, italic: false, strike: false, code: true, link: None });
                }
            }
            _ => {}
        }
    }
    let d = list_stack.len();
    flush(&mut blocks, &mut spans, block_start, quote, &mut item_marker, d);
    Rendered { key, blocks }
}

fn spans_ui(ui: &mut Ui, spans: &[Span], size: f32, force_bold: bool, c: &Colors) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for s in spans {
            match s {
                Span::Break => {
                    ui.end_row();
                }
                Span::Text { text, bold, italic, strike, code, link } => {
                    let mut rt = RichText::new(text.as_str()).size(size);
                    if *code {
                        rt = rt.font(FontId::new(size * 0.92, FontFamily::Monospace)).background_color(c.code_bg);
                    }
                    if (*bold || force_bold) && !*code {
                        rt = rt.color(c.text);
                        if c.bold {
                            rt = rt.family(FontFamily::Name("bold".into()));
                        } else {
                            rt = rt.strong();
                        }
                    } else {
                        rt = rt.color(c.text);
                    }
                    if *italic {
                        rt = rt.italics();
                    }
                    if *strike {
                        rt = rt.strikethrough();
                    }
                    if let Some(url) = link {
                        let r = ui.add(egui::Label::new(rt.color(c.accent).underline()).sense(Sense::click()));
                        if r.clicked() {
                            crate::system::open_url(url);
                        }
                        r.on_hover_text(url.as_str()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    } else {
                        ui.label(rt);
                    }
                }
            }
        }
    });
}

/// Draws the document. Returns the source byte offset of a block the user clicked (to start editing there).
pub fn show(ui: &mut Ui, r: &Rendered, base: f32, c: &Colors) -> Option<usize> {
    let mut clicked = None;
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let w = ui.available_width().min(860.0);
        let side = ((ui.available_width() - w) / 2.0).max(16.0);
        ui.add_space(18.0);
        ui.horizontal_top(|ui| {
            ui.add_space(side);
            ui.vertical(|ui| {
            ui.set_max_width(w);
            ui.spacing_mut().item_spacing.y = 6.0;
            for (off, b) in &r.blocks {
                let resp = ui.scope(|ui| match b {
                    Block::Heading(l, spans) => {
                        let size = base * [2.0, 1.6, 1.3, 1.15, 1.05, 1.0][(*l as usize - 1).min(5)];
                        ui.add_space(if *l <= 2 { 10.0 } else { 6.0 });
                        spans_ui(ui, spans, size, true, c);
                        if *l <= 2 {
                            let y = ui.cursor().top() + 2.0;
                            ui.painter().hline(ui.min_rect().left()..=ui.min_rect().left() + w, y, Stroke::new(1.0, c.code_bg));
                            ui.add_space(6.0);
                        }
                    }
                    Block::Para(spans) => spans_ui(ui, spans, base, false, c),
                    Block::Item { depth, marker, spans } => {
                        ui.horizontal(|ui| {
                            ui.add_space(8.0 + *depth as f32 * 22.0);
                            match marker {
                                Marker::Bullet => {
                                    let (rect, _) = ui.allocate_exact_size(vec2(16.0, base * 1.3), Sense::hover());
                                    let r0 = if *depth % 2 == 0 { 3.0 } else { 2.5 };
                                    if *depth % 2 == 0 {
                                        ui.painter().circle_filled(rect.center(), r0, c.text);
                                    } else {
                                        ui.painter().circle_stroke(rect.center(), r0, Stroke::new(1.2, c.text));
                                    }
                                }
                                Marker::Number(n) => {
                                    ui.add_sized(vec2(24.0, base * 1.3), egui::Label::new(RichText::new(format!("{n}.")).size(base).color(c.weak)));
                                }
                                Marker::Task(done) => {
                                    let (rect, _) = ui.allocate_exact_size(vec2(20.0, base * 1.3), Sense::hover());
                                    let bx = egui::Rect::from_center_size(rect.center(), vec2(13.0, 13.0));
                                    if *done {
                                        ui.painter().rect_filled(bx, 3.0, c.accent);
                                        let p = |x: f32, y: f32| bx.min + vec2(x * 13.0, y * 13.0);
                                        ui.painter().line_segment([p(0.22, 0.52), p(0.43, 0.72)], Stroke::new(2.0, Color32::WHITE));
                                        ui.painter().line_segment([p(0.43, 0.72), p(0.8, 0.3)], Stroke::new(2.0, Color32::WHITE));
                                    } else {
                                        ui.painter().rect_stroke(bx, 3.0, Stroke::new(1.3, c.weak), egui::StrokeKind::Inside);
                                    }
                                }
                            }
                            ui.vertical(|ui| spans_ui(ui, spans, base, false, c));
                        });
                    }
                    Block::Quote(depth, spans) => {
                        let top = ui.cursor().top();
                        ui.horizontal(|ui| {
                            ui.add_space(14.0 * *depth as f32 + 4.0);
                            ui.vertical(|ui| spans_ui(ui, spans, base, false, &Colors { text: c.weak, ..*c }));
                        });
                        let bottom = ui.min_rect().bottom();
                        for d in 0..*depth {
                            let x = ui.min_rect().left() + 3.0 + d as f32 * 14.0;
                            ui.painter().vline(x, top..=bottom, Stroke::new(3.0, c.code_bg));
                        }
                    }
                    Block::Code(text) => {
                        egui::Frame::new().fill(c.code_bg).corner_radius(6.0).inner_margin(10.0).show(ui, |ui| {
                            ui.set_min_width(w - 20.0);
                            ui.label(RichText::new(text.as_str()).font(FontId::new(base * 0.92, FontFamily::Monospace)).color(c.text));
                        });
                    }
                    Block::Rule => {
                        ui.add_space(6.0);
                        let y = ui.cursor().top();
                        ui.painter().hline(ui.min_rect().left()..=ui.min_rect().left() + w, y, Stroke::new(1.5, c.code_bg));
                        ui.add_space(8.0);
                    }
                    Block::Table { head, rows } => {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        egui::Grid::new(("md-table", *off)).striped(true).spacing(vec2(18.0, 6.0)).show(ui, |ui| {
                            for cell in head {
                                spans_ui(ui, cell, base, true, c);
                            }
                            ui.end_row();
                            for row in rows {
                                for cell in row {
                                    spans_ui(ui, cell, base, false, c);
                                }
                                ui.end_row();
                            }
                        });
                    }
                });
                let r = ui.interact(resp.response.rect, ui.scope_id().with(("md-block", *off)), Sense::click());
                if r.double_clicked() {
                    clicked = Some(*off);
                }
            }
            ui.add_space(40.0);
            });
        });
    });
    clicked
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_common_markdown() {
        let r = parse("# Title\n\nSome **bold** and *it* `code`.\n\n- a\n  - b\n- [x] done\n\n1. one\n2. two\n\n> quote\n\n```\nx = 1\n```\n\n---\n\n| A | B |\n|---|---|\n| 1 | 2 |\n", (0, 0));
        let kinds: Vec<&str> = r
            .blocks
            .iter()
            .map(|(_, b)| match b {
                Block::Heading(..) => "h",
                Block::Para(_) => "p",
                Block::Item { .. } => "i",
                Block::Quote(..) => "q",
                Block::Code(_) => "c",
                Block::Rule => "r",
                Block::Table { .. } => "t",
            })
            .collect();
        assert_eq!(kinds.join(""), "hpiiiiiqcrt");
    }
}
