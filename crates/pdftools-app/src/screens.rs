use crate::icons::{draw_icon, draw_tool_illustration, Icon, ToolKind};
use crate::theme::{
    self, card_frame, centered_container, checkbox_row, draw_dashed_rect, draw_scan_icon_tile,
    draw_upload_circle, font_bold, font_mono, font_regular, hairline_h, hairline_v,
    ink_button_sized, ink_icon_button, paint_banded_card_chrome, pill_badge, pill_badge_icon,
    progress_bar, progress_bar_shimmer, segmented_progress_bar, soft_card_frame,
    styled_text_edit, styled_text_edit_ex, t_body_md, t_body_sm, t_headline_lg, t_headline_md,
    t_label_lg, t_label_md, t_mono_md, t_mono_sm, t_title_md, tag_badge_sm, toggle_switch,
    BtnVariant, InkPalette,
};
use crate::{
    llm_mode_short_label, provider_model_presets, ActiveScreen, BatchStatus, ImportMode,
    InkMarkApp, LlmChoice, MODEL_PRESETS, PROVIDERS, SETTINGS_ACTIVE_LLM_MODES,
};
use eframe::egui::{
    self, Align, Color32, CornerRadius, CursorIcon, Layout, Margin, Pos2, Rect, RichText, Sense,
    Stroke, StrokeKind, Ui, Vec2,
};
use pdftools_core::models::AutoStage;
use pdftools_core::service::PdfTocService;
use std::path::{Path, PathBuf};

// ============================================================================
// Slim Top Bar (46px, bottom hairline only)
// ============================================================================

pub fn render_top_bar(app: &mut InkMarkApp, ctx: &egui::Context, p: InkPalette) {
    let resp = egui::TopBottomPanel::top("inkmark_top_bar")
        .exact_height(46.0)
        .frame(
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::NONE)
                .inner_margin(Margin::symmetric(16, 0)),
        )
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;

                // Brand mark + title
                theme::draw_brand_logo(ui, p);
                let brand_resp = ui
                    .add(
                        egui::Label::new(t_title_md("InkMark PDF", p.text))
                            .sense(Sense::click()),
                    )
                    .on_hover_cursor(CursorIcon::PointingHand);
                if brand_resp.clicked() {
                    app.screen = ActiveScreen::Toolbox;
                }

                ui.add_space(4.0);
                hairline_v(ui, 16.0, p.outline_variant);
                ui.add_space(4.0);

                if app.screen == ActiveScreen::Toolbox {
                    let _ = ink_button_sized(
                        ui,
                        Some(Icon::GridView),
                        "工具箱",
                        BtnVariant::NavActive,
                        30.0,
                        0.0,
                        p,
                    );
                } else {
                    if ink_button_sized(
                        ui,
                        Some(Icon::ArrowLeft),
                        "工具箱",
                        BtnVariant::Ghost,
                        30.0,
                        0.0,
                        p,
                    )
                    .clicked()
                    {
                        app.screen = ActiveScreen::Toolbox;
                    }
                    ui.label(t_body_sm("/", p.outline_variant));
                    let module_name = match app.screen {
                        ActiveScreen::Split => "拆分",
                        ActiveScreen::Audit => "体检",
                        ActiveScreen::Zotero => "Zotero",
                        _ => "目录",
                    };
                    pill_badge(ui, module_name, p.badge_module_bg, p.secondary);

                    let in_toc_workflow = matches!(
                        app.screen,
                        ActiveScreen::Import
                            | ActiveScreen::Recognizing
                            | ActiveScreen::Compare
                            | ActiveScreen::Batch
                            | ActiveScreen::Settings
                    );
                    if in_toc_workflow {
                        ui.add_space(4.0);
                        hairline_v(ui, 16.0, p.outline_variant);
                        ui.add_space(2.0);

                        let nav_var = |active: bool| {
                            if active {
                                BtnVariant::NavActive
                            } else {
                                BtnVariant::Ghost
                            }
                        };
                        if ink_button_sized(
                            ui,
                            Some(Icon::UploadFile),
                            "导入",
                            nav_var(app.screen == ActiveScreen::Import),
                            30.0,
                            0.0,
                            p,
                        )
                        .clicked()
                        {
                            app.screen = ActiveScreen::Import;
                        }
                        if ink_button_sized(
                            ui,
                            Some(Icon::Compare),
                            "对比",
                            nav_var(matches!(
                                app.screen,
                                ActiveScreen::Compare | ActiveScreen::Recognizing
                            )),
                            30.0,
                            0.0,
                            p,
                        )
                        .clicked()
                        {
                            app.screen = ActiveScreen::Compare;
                        }
                        if ink_button_sized(
                            ui,
                            Some(Icon::Bolt),
                            "批量",
                            nav_var(app.screen == ActiveScreen::Batch),
                            30.0,
                            0.0,
                            p,
                        )
                        .clicked()
                        {
                            app.screen = ActiveScreen::Batch;
                        }
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let on_settings = app.screen == ActiveScreen::Settings;
                    let settings_var = if on_settings {
                        BtnVariant::NavActive
                    } else {
                        BtnVariant::OutlineSubtle
                    };
                    if ink_button_sized(
                        ui,
                        Some(Icon::Settings),
                        "设置",
                        settings_var,
                        30.0,
                        72.0,
                        p,
                    )
                    .clicked()
                    {
                        if on_settings {
                            app.screen = app.prev_screen;
                        } else {
                            app.prev_screen = app.screen;
                            app.sync_settings_from_config();
                            app.screen = ActiveScreen::Settings;
                        }
                    }

                    let theme_icon = if app.dark_mode { Icon::Sun } else { Icon::Moon };
                    let theme_resp = ink_icon_button(
                        ui,
                        theme_icon,
                        BtnVariant::Ghost,
                        Vec2::splat(30.0),
                        15.0,
                        p,
                    )
                    .on_hover_text(if app.dark_mode {
                        "切换为浅色模式"
                    } else {
                        "切换为深色模式"
                    });
                    if theme_resp.clicked() {
                        app.set_dark_mode(!app.dark_mode, ctx);
                    }
                });
            });
        });

    // Crisp 1px bottom hairline only
    let r = resp.response.rect;
    ctx.layer_painter(resp.response.layer_id).line_segment(
        [Pos2::new(r.left(), r.bottom() - 0.5), Pos2::new(r.right(), r.bottom() - 0.5)],
        Stroke::new(1.0_f32, p.outline_variant),
    );
}

// ============================================================================
// Global Auto-Expiring Floating Toast (3.5s + manual close ×)
// ============================================================================

pub fn render_toast(app: &mut InkMarkApp, ctx: &egui::Context, p: InkPalette) {
    let Some(msg) = app.toast_msg.clone() else {
        return;
    };
    let mut dismissed = false;
    egui::Area::new(egui::Id::new("inkmark_global_toast"))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -20.0))
        .interactable(true)
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(p.card)
                .stroke(Stroke::new(1.2_f32, p.secondary))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(14, 8))
                .shadow(egui::Shadow {
                    offset: [0, 4],
                    blur: 14,
                    spread: 0,
                    color: Color32::from_black_alpha(38),
                })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        draw_icon(ui.painter(), ir.center(), 15.0, Icon::InfoCircle, p.secondary);
                        ui.label(t_label_md(&msg, p.text));
                        if ink_icon_button(
                            ui,
                            Icon::Close,
                            BtnVariant::Ghost,
                            Vec2::splat(22.0),
                            12.0,
                            p,
                        )
                        .on_hover_text("关闭提示")
                        .clicked()
                        {
                            dismissed = true;
                        }
                    });
                });
        });
    if dismissed {
        app.clear_toast();
    }
}

// ============================================================================
// Screen 1: Toolbox (1024px centered, outer ScrollArea)
// ============================================================================

pub fn render_toolbox(app: &mut InkMarkApp, ui: &mut Ui, ctx: &egui::Context, p: InkPalette) {
    egui::ScrollArea::vertical()
        .id_salt("toolbox_outer_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            centered_container(ui, 1024.0, |ui| {
                ui.add_space(2.0);
                // Stage header (single 36px vertically centered row)
                let hdr_w = ui.available_width().max(160.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(hdr_w, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(t_headline_md("工具箱", p.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ink_button_sized(
                                ui,
                                Some(Icon::FolderOpen),
                                "打开 PDF",
                                BtnVariant::Primary,
                                36.0,
                                108.0,
                                p,
                            )
                            .clicked()
                            {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("PDF 文件", &["pdf"])
                                    .pick_file()
                                {
                                    app.load_single_pdf(path, ctx, true);
                                }
                            }
                        });
                    },
                );

                ui.add_space(12.0);

                // 3x2 Tool cards grid (gap 16, row_gap 12, h 152, top 112, bottom 40, flush right edge)
                let tools: &[(ToolKind, &str, bool)] = &[
                    (ToolKind::TocAuto, "自动目录", true),
                    (ToolKind::Split, "按章拆分", true),
                    (ToolKind::Audit, "目录体检", true),
                    (ToolKind::Zotero, "Zotero", true),
                    (ToolKind::Merge, "合并重排", false),
                    (ToolKind::Compress, "体积压缩", false),
                ];

                let gap = 16.0;
                let row_gap = 12.0;
                let total_w = ui.available_width().max(180.0);
                let base_card_w = ((total_w - gap * 2.0) / 3.0).floor().max(160.0);
                let card_h = 152.0;
                let top_h = 112.0;

                for (r_idx, row) in tools.chunks(3).enumerate() {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for (c_idx, &(kind, title, enabled)) in row.iter().enumerate() {
                            let card_w = if c_idx == 2 {
                                (total_w - (base_card_w + gap) * 2.0).max(160.0)
                            } else {
                                base_card_w
                            };
                            let (rect, mut resp) =
                                ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                            if enabled && resp.hovered() {
                                resp = resp.on_hover_cursor(CursorIcon::PointingHand);
                            }
                            let hovered = enabled && resp.hovered();
                            let painter = ui.painter();

                            // Card outer fill
                            painter.rect_filled(rect, CornerRadius::same(12), p.card);

                            // Top illustration band (#F1F8FF, 126px)
                            let top_rect = Rect::from_min_max(
                                rect.min,
                                Pos2::new(rect.max.x, rect.min.y + top_h),
                            );
                            painter.rect_filled(
                                top_rect,
                                CornerRadius {
                                    nw: 12,
                                    ne: 12,
                                    sw: 0,
                                    se: 0,
                                },
                                p.tile_tint,
                            );
                            draw_tool_illustration(painter, top_rect, kind, p);

                            // Divider line between top illustration & 42px white label band
                            painter.line_segment(
                                [
                                    Pos2::new(rect.left() + 1.0, top_rect.bottom()),
                                    Pos2::new(rect.right() - 1.0, top_rect.bottom()),
                                ],
                                Stroke::new(1.0_f32, p.outline_variant),
                            );

                            // Bottom label (42px, 15px Bold)
                            let bot_rect = Rect::from_min_max(
                                Pos2::new(rect.min.x, top_rect.bottom()),
                                rect.max,
                            );
                            painter.text(
                                bot_rect.center(),
                                egui::Align2::CENTER_CENTER,
                                title,
                                font_bold(15.0),
                                if enabled { p.text } else { p.text_muted },
                            );

                            // Subtle coming-soon pill on disabled tools
                            if !enabled {
                                let badge = Rect::from_min_size(
                                    rect.right_top() + Vec2::new(-62.0, 10.0),
                                    Vec2::new(50.0, 20.0),
                                );
                                painter.rect_filled(
                                    badge,
                                    CornerRadius::same(255),
                                    p.surface_container,
                                );
                                painter.text(
                                    badge.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "规划中",
                                    font_regular(11.0),
                                    p.text_muted,
                                );
                            }

                            // Outer border on top (hover 1.5px #2D5B8F for enabled cards)
                            let border = if hovered {
                                Stroke::new(1.5_f32, p.secondary)
                            } else {
                                Stroke::new(1.0_f32, p.outline_variant)
                            };
                            painter.rect_stroke(
                                rect,
                                CornerRadius::same(12),
                                border,
                                StrokeKind::Inside,
                            );

                            if resp.clicked() {
                                match kind {
                                    ToolKind::TocAuto => app.screen = ActiveScreen::Import,
                                    ToolKind::Split => {
                                        if app.split_pdf_path.is_none() {
                                            if let Some(info) = &app.inspect {
                                                let p_buf = PathBuf::from(&info.pdf_path);
                                                if p_buf.exists() {
                                                    app.load_split_pdf(p_buf, ctx);
                                                }
                                            }
                                        }
                                        app.screen = ActiveScreen::Split;
                                    }
                                    ToolKind::Audit => app.screen = ActiveScreen::Audit,
                                    ToolKind::Zotero => {
                                        app.screen = ActiveScreen::Zotero;
                                        if app.zotero_items.is_empty()
                                            && !app.zotero_loading
                                            && !app.is_demo_mode()
                                        {
                                            app.trigger_zotero_scan(ctx);
                                        }
                                    }
                                    _ => {
                                        app.show_toast(format!("「{title}」即将支持"), ctx);
                                    }
                                }
                            }
                        }
                    });
                    if r_idx == 0 {
                        ui.add_space(row_gap);
                    }
                }

                ui.add_space(14.0);

                // Banded 最近任务 card (flush #F8F7FB header band + 40px rows; fits 5 items cleanly at 1080x760)
                let header_h = 36.0;
                let row_h = 40.0;
                let rows_h = if app.recent_tasks.is_empty() {
                    54.0
                } else {
                    app.recent_tasks.len() as f32 * row_h
                };
                let card_total_h = header_h + rows_h;
                let (card_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), card_total_h),
                    Sense::hover(),
                );
                paint_banded_card_chrome(
                    ui.painter(),
                    card_rect,
                    header_h,
                    0.0,
                    p.header_tint,
                    None,
                    p,
                );

                // Header band content
                let hdr_rect = Rect::from_min_max(
                    card_rect.min,
                    Pos2::new(card_rect.max.x, card_rect.min.y + header_h),
                )
                .shrink2(Vec2::new(16.0, 0.0));
                let mut hdr_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(hdr_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                hdr_ui.spacing_mut().item_spacing.x = 8.0;
                let (ic_r, _) = hdr_ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                draw_icon(hdr_ui.painter(), ic_r.center(), 15.0, Icon::History, p.secondary);
                hdr_ui.label(t_label_md("最近任务", p.text));

                // Body rows
                let mut open_path: Option<PathBuf> = None;
                let mut remove_idx: Option<usize> = None;

                if app.recent_tasks.is_empty() {
                    let empty_rect = Rect::from_min_max(
                        Pos2::new(card_rect.min.x, card_rect.min.y + header_h),
                        card_rect.max,
                    );
                    ui.painter().text(
                        empty_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "暂无最近任务",
                        font_regular(12.5),
                        p.text_muted,
                    );
                } else {
                    for (idx, task) in app.recent_tasks.iter().enumerate() {
                        let y0 = card_rect.min.y + header_h + idx as f32 * row_h;
                        let row_rect = Rect::from_min_max(
                            Pos2::new(card_rect.min.x + 1.0, y0),
                            Pos2::new(card_rect.max.x - 1.0, y0 + row_h),
                        );

                        if idx > 0 {
                            ui.painter().line_segment(
                                [
                                    Pos2::new(row_rect.left() + 14.0, row_rect.top()),
                                    Pos2::new(row_rect.right() - 14.0, row_rect.top()),
                                ],
                                Stroke::new(
                                    1.0_f32,
                                    Color32::from_rgba_unmultiplied(
                                        p.outline_variant.r(),
                                        p.outline_variant.g(),
                                        p.outline_variant.b(),
                                        150,
                                    ),
                                ),
                            );
                        }

                        // Subtle row hover highlight
                        let pointer_in = ui
                            .ctx()
                            .pointer_hover_pos()
                            .is_some_and(|pos| row_rect.contains(pos));
                        if pointer_in {
                            let is_last = idx + 1 == app.recent_tasks.len();
                            ui.painter().rect_filled(
                                row_rect,
                                CornerRadius {
                                    nw: 0,
                                    ne: 0,
                                    sw: if is_last { 11 } else { 0 },
                                    se: if is_last { 11 } else { 0 },
                                },
                                p.surface_low,
                            );
                        }

                        let inner_row = row_rect.shrink2(Vec2::new(16.0, 0.0));
                        let mut r_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(inner_row)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        r_ui.spacing_mut().item_spacing.x = 10.0;

                        let is_batch = task.path.is_empty();
                        let row_icon = if is_batch { Icon::Bolt } else { Icon::PdfFile };
                        let (ir, _) = r_ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        draw_icon(r_ui.painter(), ir.center(), 16.0, row_icon, p.secondary);

                        // Right section width reserved for status + time + trash
                        let right_reserve = 220.0;
                        let name_w = (r_ui.available_width() - right_reserve).max(120.0);
                        r_ui.allocate_ui_with_layout(
                            Vec2::new(name_w, 24.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                let name_resp = ui
                                    .add(
                                        egui::Label::new(t_body_md(&task.label, p.text))
                                            .truncate()
                                            .sense(Sense::click()),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand)
                                    .on_hover_text(&task.label);
                                if name_resp.clicked() {
                                    open_path = Some(PathBuf::from(&task.path));
                                }
                            },
                        );

                        r_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 14.0;

                            let trash_resp = ink_icon_button(
                                ui,
                                Icon::Trash,
                                BtnVariant::Ghost,
                                Vec2::splat(26.0),
                                14.0,
                                p,
                            )
                            .on_hover_text("移除记录");
                            if trash_resp.clicked() {
                                remove_idx = Some(idx);
                            }

                            ui.label(t_body_sm(&task.time_label, p.text_muted));

                            let st_col = if task.is_success {
                                p.success
                            } else {
                                p.secondary
                            };
                            ui.label(t_label_md(&task.status_label, st_col));
                        });
                    }
                }

                if let Some(i) = remove_idx {
                    app.remove_recent_task(i);
                }
                if let Some(path) = open_path {
                    if !path.as_os_str().is_empty() && path.exists() {
                        app.load_single_pdf(path, ctx, true);
                    } else {
                        app.screen = ActiveScreen::Batch;
                    }
                }

                ui.add_space(12.0);
            });
        });
}

// ============================================================================
// Screen 2: Import (896px centered, outer ScrollArea, dynamic vertical centering)
// ============================================================================

pub fn render_import(app: &mut InkMarkApp, ui: &mut Ui, ctx: &egui::Context, p: InkPalette) {
    let avail_h = ui.available_height();
    let h_id = egui::Id::new("inkmark_import_measured_h");
    let measured_h: f32 = ctx.data(|d| d.get_temp::<f32>(h_id).unwrap_or(428.0));
    let pill_w_id = egui::Id::new("inkmark_import_pill_w");
    let measured_pill_w: f32 = ctx.data(|d| d.get_temp::<f32>(pill_w_id).unwrap_or(260.0));

    egui::ScrollArea::vertical()
        .id_salt("import_outer_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let prev_sy = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.0;
            let top_pad = ((avail_h - measured_h) * 0.44).max(12.0);
            ui.add_space(top_pad);
            let y_start = ui.cursor().top();

            centered_container(ui, 896.0, |ui| {
                ui.spacing_mut().item_spacing.y = prev_sy;
                // Centered title
                ui.vertical_centered(|ui| {
                    ui.label(t_headline_lg("导入 PDF", p.text));
                });

                ui.add_space(16.0);

                // Centered bordered mode switcher (240px)
                ui.vertical_centered(|ui| {
                    let switcher_w = 240.0;
                    let switcher_h = 38.0;
                    let (sw_rect, _) = ui.allocate_exact_size(
                        Vec2::new(switcher_w, switcher_h),
                        Sense::hover(),
                    );
                    ui.painter().rect(
                        sw_rect,
                        CornerRadius::same(10),
                        p.surface_container,
                        Stroke::new(1.0_f32, p.outline_variant),
                        StrokeKind::Inside,
                    );

                    let pad = 4.0;
                    let tab_w = (switcher_w - pad * 2.0 - 4.0) * 0.5;
                    let tab_h = switcher_h - pad * 2.0;

                    let tabs = [
                        (ImportMode::Single, Icon::Compare, "单文件"),
                        (ImportMode::Batch, Icon::Bolt, "批量处理"),
                    ];
                    for (idx, (mode, icon, label)) in tabs.iter().enumerate() {
                        let x = sw_rect.left() + pad + idx as f32 * (tab_w + 4.0);
                        let tr = Rect::from_min_size(
                            Pos2::new(x, sw_rect.top() + pad),
                            Vec2::new(tab_w, tab_h),
                        );
                        let resp = ui
                            .interact(tr, ui.id().with(("import_mode_tab", idx)), Sense::click())
                            .on_hover_cursor(CursorIcon::PointingHand);
                        let active = app.import_mode == *mode;
                        if active {
                            ui.painter().rect(
                                tr,
                                CornerRadius::same(7),
                                p.card,
                                Stroke::new(1.0_f32, p.outline_variant),
                                StrokeKind::Inside,
                            );
                        } else if resp.hovered() {
                            let hover_bg = if p.is_dark() {
                                p.surface_container_high
                            } else {
                                Color32::from_rgba_unmultiplied(255, 255, 255, 130)
                            };
                            ui.painter().rect_filled(tr, CornerRadius::same(7), hover_bg);
                        }
                        let fg = if active { p.text } else { p.text_muted };
                        let font = if active {
                            font_bold(12.5)
                        } else {
                            font_regular(12.5)
                        };
                        let galley = ui.painter().layout_no_wrap((*label).to_owned(), font, fg);
                        let icon_sz = 14.0;
                        let total_cw = icon_sz + 6.0 + galley.size().x;
                        let sx = tr.center().x - total_cw * 0.5;
                        draw_icon(
                            ui.painter(),
                            Pos2::new(sx + icon_sz * 0.5, tr.center().y),
                            icon_sz,
                            *icon,
                            fg,
                        );
                        ui.painter().galley(
                            Pos2::new(sx + icon_sz + 6.0, tr.center().y - galley.size().y * 0.5),
                            galley,
                            fg,
                        );
                        if resp.clicked() {
                            app.import_mode = *mode;
                        }
                    }
                });

                ui.add_space(20.0);

                // ~268px clickable dashed dropzone
                let drop_w = ui.available_width().max(160.0);
                let drop_h = 268.0;
                let (rect, drop_resp) =
                    ui.allocate_exact_size(Vec2::new(drop_w, drop_h), Sense::click());
                let drop_hovered = drop_resp.hovered();
                if drop_hovered {
                    ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                }

                let painter = ui.painter();
                let fill = if drop_hovered { p.tile_tint } else { p.card };
                let dash_col = if drop_hovered { p.secondary } else { p.outline };
                painter.rect_filled(rect, CornerRadius::same(16), fill);
                draw_dashed_rect(
                    painter,
                    rect.shrink(1.0),
                    16.0,
                    Stroke::new(2.0_f32, dash_col),
                    8.0,
                    6.0,
                );

                let mut trigger_pick = false;
                let mut trigger_pick_folder = false;
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink(24.0))
                        .layout(Layout::top_down(Align::Center)),
                );
                child.add_space(22.0);
                draw_upload_circle(&mut child, p);
                child.add_space(16.0);
                let title = if app.import_mode == ImportMode::Single {
                    "拖拽 PDF 到此处"
                } else {
                    "拖拽多个 PDF 到此处"
                };
                child.label(t_headline_md(title, p.text));
                child.add_space(18.0);

                if app.import_mode == ImportMode::Single {
                    let btn_resp = ink_button_sized(
                        &mut child,
                        Some(Icon::FolderOpen),
                        "选择 PDF",
                        BtnVariant::Primary,
                        40.0,
                        136.0,
                        p,
                    );
                    if btn_resp.clicked() || (drop_resp.clicked() && !btn_resp.hovered()) {
                        trigger_pick = true;
                    }
                } else {
                    let mut any_btn_hovered = false;
                    let btns_w = 148.0 + 12.0 + 124.0;
                    centered_container(&mut child, btns_w, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            let files_resp = ink_button_sized(
                                ui,
                                Some(Icon::FolderOpen),
                                "选择多个 PDF",
                                BtnVariant::Primary,
                                40.0,
                                148.0,
                                p,
                            );
                            let folder_resp = ink_button_sized(
                                ui,
                                Some(Icon::FolderUpload),
                                "选择文件夹",
                                BtnVariant::OutlineAccent,
                                40.0,
                                124.0,
                                p,
                            );
                            any_btn_hovered = files_resp.hovered() || folder_resp.hovered();
                            if files_resp.clicked() {
                                trigger_pick = true;
                            }
                            if folder_resp.clicked() {
                                trigger_pick_folder = true;
                            }
                        });
                    });
                    if drop_resp.clicked() && !any_btn_hovered {
                        trigger_pick = true;
                    }
                }

                if trigger_pick_folder {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        app.add_batch_folder(&dir);
                        app.screen = ActiveScreen::Batch;
                    }
                } else if trigger_pick {
                    if app.import_mode == ImportMode::Single {
                        if let Some(path) = rfd::FileDialog::new()
                            .add_filter("PDF 文件", &["pdf"])
                            .pick_file()
                        {
                            app.load_single_pdf(path, ctx, true);
                        }
                    } else if let Some(paths) = rfd::FileDialog::new()
                        .add_filter("PDF 文件", &["pdf"])
                        .pick_files()
                    {
                        app.add_batch_files(paths);
                        app.screen = ActiveScreen::Batch;
                    }
                }

                ui.add_space(16.0);

                // Symmetrical bottom pill bar (14px exact left/right padding via 1-frame measured width)
                let summary_txt = app.effective_llm_summary();
                let mut actual_pill_w = measured_pill_w;
                let pill_box_w = measured_pill_w.min(ui.available_width().max(160.0));
                centered_container(ui, pill_box_w, |ui| {
                    let frame_resp = egui::Frame::new()
                        .fill(p.card)
                        .stroke(Stroke::new(1.0_f32, p.outline_variant))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(14, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                                draw_icon(
                                    ui.painter(),
                                    ir.center(),
                                    14.0,
                                    Icon::Psychology,
                                    p.secondary,
                                );
                                ui.label(t_label_md("LLM:", p.text));
                                ui.label(t_body_sm(summary_txt, p.text_muted));
                                hairline_v(ui, 12.0, p.outline_variant);
                                let link = ui
                                    .add(
                                        egui::Label::new(t_label_md("设置", p.secondary))
                                            .sense(Sense::click()),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand);
                                if link.clicked() {
                                    app.prev_screen = ActiveScreen::Import;
                                    app.sync_settings_from_config();
                                    app.screen = ActiveScreen::Settings;
                                }
                                hairline_v(ui, 12.0, p.outline_variant);
                                let (zr, _) =
                                    ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                                draw_icon(
                                    ui.painter(),
                                    zr.center(),
                                    13.0,
                                    Icon::Library,
                                    p.secondary,
                                );
                                let zlink = ui
                                    .add(
                                        egui::Label::new(t_label_md("Zotero", p.secondary))
                                            .sense(Sense::click()),
                                    )
                                    .on_hover_cursor(CursorIcon::PointingHand);
                                if zlink.clicked() {
                                    app.screen = ActiveScreen::Zotero;
                                    if app.zotero_items.is_empty()
                                        && !app.zotero_loading
                                        && !app.is_demo_mode()
                                    {
                                        app.trigger_zotero_scan(ctx);
                                    }
                                }
                            });
                        });
                    actual_pill_w = frame_resp.response.rect.width();
                });
                if (actual_pill_w - measured_pill_w).abs() > 1.0 && actual_pill_w > 40.0 {
                    ctx.data_mut(|d| d.insert_temp(pill_w_id, actual_pill_w));
                    ctx.request_repaint();
                }
            });

            let actual_h = (ui.cursor().top() - y_start).max(120.0);
            if (actual_h - measured_h).abs() > 1.0 {
                ctx.data_mut(|d| d.insert_temp(h_id, actual_h));
                ctx.request_repaint();
            }
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = prev_sy;
        });
}

// ============================================================================
// Screen 3: Recognizing (768px centered, dynamic ctx.data optical centering)
// ============================================================================

pub fn render_recognizing(app: &mut InkMarkApp, ui: &mut Ui, p: InkPalette) {
    let time = ui.input(|i| i.time);
    if app.is_busy() {
        ui.ctx().request_repaint();
    }

    let avail_h = ui.available_height();
    let h_id = egui::Id::new("inkmark_recognizing_measured_h");
    let measured_h: f32 = ui.ctx().data(|d| d.get_temp::<f32>(h_id).unwrap_or(560.0));

    egui::ScrollArea::vertical()
        .id_salt("recognizing_outer_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let prev_sy = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 0.0;
            let top_pad = ((avail_h - measured_h) * 0.44).max(12.0);
            ui.add_space(top_pad);
            let y_start = ui.cursor().top();

            centered_container(ui, 768.0, |ui| {
                ui.spacing_mut().item_spacing.y = prev_sy;
                card_frame(p).inner_margin(Margin::same(28)).show(ui, |ui| {
                    ui.set_width(ui.available_width().max(160.0));
                    let pct = (app.progress_pct * 100.0).round() as i32;

                    // Header: 64x80 portrait scanner tile + optically centered title + % pill
                    let hdr_w = ui.available_width().max(160.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(hdr_w, 80.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            draw_scan_icon_tile(ui, p, time);
                            ui.add_space(14.0);
                            let mid_w = (ui.available_width() - 88.0).max(140.0);
                            let has_name = app.inspect.is_some();
                            let title_top_pad = if has_name { 17.0 } else { 27.0 };
                            ui.allocate_ui_with_layout(
                                Vec2::new(mid_w, 80.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.add_space(title_top_pad);
                                    ui.label(t_headline_md("正在识别目录...", p.text));
                                    if let Some(info) = &app.inspect {
                                        let name = Path::new(&info.pdf_path)
                                            .file_name()
                                            .and_then(|s| s.to_str())
                                            .unwrap_or(&info.pdf_path);
                                        ui.add_space(2.0);
                                        ui.add(
                                            egui::Label::new(t_body_sm(name, p.text_muted))
                                                .truncate(),
                                        )
                                        .on_hover_text(name);
                                    }
                                },
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let txt = format!("{pct}%");
                                let g = ui.painter().layout_no_wrap(
                                    txt,
                                    font_mono(13.0),
                                    p.on_primary_container,
                                );
                                let sz = Vec2::new(g.size().x + 22.0, 26.0);
                                let (pr, _) = ui.allocate_exact_size(sz, Sense::hover());
                                ui.painter().rect_filled(
                                    pr,
                                    CornerRadius::same(255),
                                    p.primary_container,
                                );
                                ui.painter().galley(
                                    Pos2::new(
                                        pr.center().x - g.size().x * 0.5,
                                        pr.center().y - g.size().y * 0.5,
                                    ),
                                    g,
                                    p.on_primary_container,
                                );
                            });
                        },
                    );

                    ui.add_space(20.0);
                    // 10px shimmer progress bar
                    progress_bar_shimmer(
                        ui,
                        app.progress_pct,
                        p.primary,
                        p.surface_container,
                        10.0,
                        time,
                    );
                    ui.add_space(20.0);

                    // Banded 3-step checklist container
                    let (s1_done, s2_done, s3_done) = match app.progress_stage {
                        AutoStage::DetectingToc | AutoStage::ExtractingToc { .. } => {
                            (false, false, false)
                        }
                        AutoStage::RunningLlm => (true, false, false),
                        AutoStage::VerifyingOffset => (true, true, false),
                        AutoStage::Done => (true, true, true),
                    };
                    let s1_act = matches!(
                        app.progress_stage,
                        AutoStage::DetectingToc | AutoStage::ExtractingToc { .. }
                    );
                    let s2_act = matches!(app.progress_stage, AutoStage::RunningLlm);
                    let s3_act = matches!(app.progress_stage, AutoStage::VerifyingOffset);

                    let step1_desc = match app.detected_toc_pages {
                        Some((s, e)) => format!("P.{s}-{e}"),
                        None if s1_act => app.progress_detail.clone(),
                        None => "等待".to_owned(),
                    };
                    let step2_desc = if app.llm_choice == LlmChoice::Off {
                        "跳过".to_owned()
                    } else if s2_act {
                        app.progress_detail.clone()
                    } else if s2_done {
                        "完成".to_owned()
                    } else {
                        "等待".to_owned()
                    };
                    let step3_title = match app.detected_offset {
                        Some(off) => {
                            let sign = if off >= 0 { "+" } else { "" };
                            format!("3. 校准页码偏移 ({sign}{off})")
                        }
                        None => "3. 校准页码偏移".to_owned(),
                    };
                    let step3_desc = if s3_done {
                        match app.detected_offset {
                            Some(off) => {
                                let sign = if off >= 0 { "+" } else { "" };
                                format!("{sign}{off}")
                            }
                            None => "完成".to_owned(),
                        }
                    } else if s3_act {
                        app.progress_detail.clone()
                    } else {
                        "等待".to_owned()
                    };

                    let steps = [
                        (s1_done, s1_act, "1. 提取目录页".to_owned(), step1_desc),
                        (s2_done, s2_act, "2. 整理章节层级".to_owned(), step2_desc),
                        (s3_done, s3_act, step3_title, step3_desc),
                    ];

                    let step_row_h = 44.0;
                    let list_h = step_row_h * 3.0;
                    let (list_rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width().max(160.0), list_h),
                        Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(list_rect, CornerRadius::same(10), p.surface_low);

                    let spin_angle = (time * 4.2) as f32;
                    for (idx, (done, active, title, status)) in steps.iter().enumerate() {
                        let y0 = list_rect.min.y + idx as f32 * step_row_h;
                        let r = Rect::from_min_max(
                            Pos2::new(list_rect.min.x, y0),
                            Pos2::new(list_rect.max.x, y0 + step_row_h),
                        );
                        if *active {
                            let cr = CornerRadius {
                                nw: if idx == 0 { 10 } else { 0 },
                                ne: if idx == 0 { 10 } else { 0 },
                                sw: if idx == 2 { 10 } else { 0 },
                                se: if idx == 2 { 10 } else { 0 },
                            };
                            ui.painter().rect_filled(r, cr, p.card);
                        }
                        if idx > 0 {
                            ui.painter().line_segment(
                                [
                                    Pos2::new(r.left() + 1.0, r.top()),
                                    Pos2::new(r.right() - 1.0, r.top()),
                                ],
                                Stroke::new(1.0_f32, p.outline_variant),
                            );
                        }

                        let inner = r.shrink2(Vec2::new(14.0, 0.0));
                        let mut r_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(inner)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        r_ui.spacing_mut().item_spacing.x = 10.0;

                        let (ic, ic_col) = if *done {
                            (Icon::CheckCircle, p.success)
                        } else if *active {
                            (Icon::SyncSpin(spin_angle), p.secondary)
                        } else {
                            (Icon::CircleOutline, p.outline)
                        };
                        let (ir, _) = r_ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        draw_icon(r_ui.painter(), ir.center(), 16.0, ic, ic_col);

                        let title_rt = if *active {
                            RichText::new(title).font(font_bold(13.5)).color(p.secondary)
                        } else if *done {
                            RichText::new(title).font(font_regular(13.5)).color(p.text)
                        } else {
                            RichText::new(title)
                                .font(font_regular(13.5))
                                .color(p.text_muted)
                        };
                        r_ui.label(title_rt);

                        r_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let st_col = if *done {
                                p.success
                            } else if *active {
                                p.secondary
                            } else {
                                p.text_muted
                            };
                            ui.label(t_body_sm(status, st_col));
                        });
                    }
                    ui.painter().rect_stroke(
                        list_rect,
                        CornerRadius::same(10),
                        Stroke::new(1.0_f32, p.outline_variant),
                        StrokeKind::Inside,
                    );

                    ui.add_space(18.0);

                    // Left-aligned preview header + banded preview box (unified 14px inset)
                    ui.label(t_label_md("实时预览", p.text_muted));
                    ui.add_space(6.0);

                    let shown_entries: Vec<_> =
                        app.live_preview_entries.iter().take(4).collect();
                    let show_skeleton = app.progress_pct < 0.99 || shown_entries.is_empty();
                    let skeleton_count = if shown_entries.is_empty() {
                        3
                    } else if show_skeleton {
                        1
                    } else {
                        0
                    };
                    let total_rows = shown_entries.len() + skeleton_count;
                    let prow_h = 34.0;
                    let (prev_rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width().max(160.0), total_rows as f32 * prow_h),
                        Sense::hover(),
                    );
                    ui.painter()
                        .rect_filled(prev_rect, CornerRadius::same(8), p.card);

                    for (idx, entry) in shown_entries.iter().enumerate() {
                        let y0 = prev_rect.min.y + idx as f32 * prow_h;
                        let rr = Rect::from_min_max(
                            Pos2::new(prev_rect.min.x, y0),
                            Pos2::new(prev_rect.max.x, y0 + prow_h),
                        );
                        if idx == 0 {
                            ui.painter().rect_filled(
                                rr,
                                CornerRadius {
                                    nw: 8,
                                    ne: 8,
                                    sw: 0,
                                    se: 0,
                                },
                                p.surface_low,
                            );
                        }
                        if idx > 0 {
                            ui.painter().line_segment(
                                [
                                    Pos2::new(rr.left() + 1.0, rr.top()),
                                    Pos2::new(rr.right() - 1.0, rr.top()),
                                ],
                                Stroke::new(1.0_f32, p.outline_variant),
                            );
                        }
                        let inner = rr.shrink2(Vec2::new(14.0, 0.0));
                        let mut r_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(inner)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        r_ui.spacing_mut().item_spacing.x = 8.0;
                        let indent = (entry.level.saturating_sub(1) as f32) * 16.0;
                        if indent > 0.0 {
                            r_ui.add_space(indent);
                        }
                        let tag = format!("H{}", entry.level.max(1));
                        let (tbg, tfg) = if entry.level <= 1 {
                            (p.primary_container, p.secondary)
                        } else {
                            (p.surface_container, p.text_muted)
                        };
                        tag_badge_sm(&mut r_ui, &tag, tbg, tfg);

                        let title_rt = if entry.level <= 1 {
                            RichText::new(&entry.title).font(font_bold(12.5)).color(p.text)
                        } else {
                            RichText::new(&entry.title)
                                .font(font_regular(12.5))
                                .color(p.text)
                        };
                        let name_w = (r_ui.available_width() - 60.0).max(80.0);
                        r_ui.allocate_ui_with_layout(
                            Vec2::new(name_w, 20.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add(egui::Label::new(title_rt).truncate());
                            },
                        );

                        r_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if entry.pdf_page > 0 {
                                ui.label(t_mono_sm(format!("P.{}", entry.pdf_page), p.secondary));
                            }
                        });
                    }

                    // Pulsing skeleton rows (dark-mode aware shimmer)
                    let pulse = (((time * 3.0).sin() * 0.5 + 0.5) * 18.0) as u8;
                    let skel_col = if p.is_dark() {
                        Color32::from_rgb(
                            p.surface_variant.r().saturating_add(pulse),
                            p.surface_variant.g().saturating_add(pulse),
                            p.surface_variant.b().saturating_add(pulse),
                        )
                    } else {
                        Color32::from_rgb(
                            p.surface_variant.r().saturating_sub(pulse),
                            p.surface_variant.g().saturating_sub(pulse),
                            p.surface_variant.b().saturating_sub(pulse),
                        )
                    };
                    for s_i in 0..skeleton_count {
                        let row_idx = shown_entries.len() + s_i;
                        let y0 = prev_rect.min.y + row_idx as f32 * prow_h;
                        let rr = Rect::from_min_max(
                            Pos2::new(prev_rect.min.x, y0),
                            Pos2::new(prev_rect.max.x, y0 + prow_h),
                        );
                        if row_idx > 0 {
                            ui.painter().line_segment(
                                [
                                    Pos2::new(rr.left() + 1.0, rr.top()),
                                    Pos2::new(rr.right() - 1.0, rr.top()),
                                ],
                                Stroke::new(1.0_f32, p.outline_variant),
                            );
                        }
                        let inner = rr.shrink2(Vec2::new(14.0, 0.0));
                        let mut r_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(inner)
                                .layout(Layout::left_to_right(Align::Center)),
                        );
                        r_ui.spacing_mut().item_spacing.x = 8.0;
                        let is_h1 = shown_entries.is_empty() && s_i == 0;
                        if !is_h1 {
                            r_ui.add_space(16.0);
                        }
                        tag_badge_sm(
                            &mut r_ui,
                            if is_h1 { "H1" } else { "H2" },
                            p.surface_container,
                            p.text_muted,
                        );
                        let bar_w = if is_h1 { 210.0 } else { 158.0 - s_i as f32 * 18.0 };
                        let (bar_r, _) =
                            r_ui.allocate_exact_size(Vec2::new(bar_w.max(90.0), 10.0), Sense::hover());
                        r_ui.painter()
                            .rect_filled(bar_r, CornerRadius::same(5), skel_col);

                        r_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (pr, _) =
                                ui.allocate_exact_size(Vec2::new(36.0, 10.0), Sense::hover());
                            ui.painter()
                                .rect_filled(pr, CornerRadius::same(5), skel_col);
                        });
                    }

                    ui.painter().rect_stroke(
                        prev_rect,
                        CornerRadius::same(8),
                        Stroke::new(1.0_f32, p.outline_variant),
                        StrokeKind::Inside,
                    );

                    ui.add_space(20.0);

                    // Footer row: [取消] left & [进入对比] right
                    ui.horizontal(|ui| {
                        if ink_button_sized(
                            ui,
                            Some(Icon::Close),
                            "取消",
                            BtnVariant::OutlineSubtle,
                            36.0,
                            84.0,
                            p,
                        )
                        .clicked()
                        {
                            app.cancel_recognition();
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ink_button_sized(
                                ui,
                                Some(Icon::Compare),
                                "进入对比",
                                BtnVariant::Primary,
                                36.0,
                                112.0,
                                p,
                            )
                            .clicked()
                            {
                                app.screen = ActiveScreen::Compare;
                            }
                        });
                    });
                });
            });

            let actual_h = (ui.cursor().top() - y_start).max(200.0);
            if (actual_h - measured_h).abs() > 1.0 {
                ui.ctx().data_mut(|d| d.insert_temp(h_id, actual_h));
                ui.ctx().request_repaint();
            }
            ui.add_space(12.0);
            ui.spacing_mut().item_spacing.y = prev_sy;
        });
}

// ============================================================================
// Screen 4: Compare (1024px centered, exact-rect-sliced 50/50 banded cards)
// ============================================================================

/// Helper to draw a single TOC line with galley-measured non-overlapping dotted leaders.
#[allow(clippy::too_many_arguments)]
fn draw_toc_leader_row(
    ui: &mut Ui,
    title: &str,
    page_txt: &str,
    level: usize,
    highlight_bg: Color32,
    active_accent: bool,
    page_color: Color32,
    clickable: bool,
    p: InkPalette,
) -> egui::Response {
    let row_w = ui.available_width().max(120.0);
    let row_h = 28.0;
    let sense = if clickable { Sense::click() } else { Sense::hover() };
    let (rect, mut resp) = ui.allocate_exact_size(Vec2::new(row_w, row_h), sense);
    if clickable && resp.hovered() {
        resp = resp.on_hover_cursor(CursorIcon::PointingHand);
    }
    let painter = ui.painter();

    let bg = if highlight_bg != Color32::TRANSPARENT {
        highlight_bg
    } else if resp.hovered() {
        p.tile_tint
    } else {
        Color32::TRANSPARENT
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(rect, CornerRadius::same(6), bg);
    }
    if active_accent {
        let bar = Rect::from_min_size(
            Pos2::new(rect.left() + 2.0, rect.top() + 5.0),
            Vec2::new(2.5, rect.height() - 10.0),
        );
        painter.rect_filled(bar, CornerRadius::same(2), p.secondary);
    }

    let indent = match level {
        0 | 1 => 0.0,
        2 => 16.0,
        _ => 32.0,
    };
    let (title_font, title_col) = match level {
        0 | 1 => (font_bold(13.5), p.text),
        2 => (font_regular(13.0), p.text),
        _ => (font_regular(12.5), p.text_muted),
    };

    let page_galley = painter.layout_no_wrap(page_txt.to_owned(), font_mono(12.5), page_color);
    let page_w = page_galley.size().x;

    let pad_x = 10.0;
    let max_title_w = (rect.width() - pad_x * 2.0 - indent - page_w - 22.0).max(50.0);
    let mut job = egui::text::LayoutJob::single_section(
        title.to_owned(),
        egui::TextFormat {
            font_id: title_font,
            color: title_col,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_title_w,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let title_galley = painter.layout_job(job);

    let title_x = rect.left() + pad_x + indent;
    let title_y = rect.center().y - title_galley.size().y * 0.5;
    painter.galley(Pos2::new(title_x, title_y), title_galley.clone(), title_col);

    let page_x = rect.right() - pad_x - page_w;
    let page_y = rect.center().y - page_galley.size().y * 0.5;

    let dots_start = title_x + title_galley.size().x + 8.0;
    let dots_end = page_x - 8.0;
    if dots_end > dots_start + 6.0 {
        let dot_y = rect.center().y + 3.0;
        let mut x = dots_start;
        while x < dots_end {
            painter.circle_filled(Pos2::new(x, dot_y), 0.85, p.outline_variant);
            x += 5.0;
        }
    }

    painter.galley(Pos2::new(page_x, page_y), page_galley, page_color);
    resp
}

/// Attempts to parse a left preview line formatted as `"title ... 12"` (or `"H1|title|12"` demo format).
fn parse_preview_toc_line(line: &str) -> Option<(usize, &str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split('\t').collect();
    if parts.len() == 3 {
        let lvl = parts[0].parse::<usize>().ok()?;
        return Some((lvl, parts[1], parts[2]));
    }
    None
}

pub fn render_compare(app: &mut InkMarkApp, ui: &mut Ui, ctx: &egui::Context, p: InkPalette) {
    let total_avail_h = ui.available_height();
    centered_container(ui, 1024.0, |ui| {
        let start_y = ui.cursor().top();

        // Stage header row 1: strictly width-budgeted file chip + [换文件] left;
        // [自动识别] + [另存为] + [写入目录] right
        let row_w = ui.available_width().max(160.0);
        let right_actions_w = 96.0 + 8.0 + 82.0 + 8.0 + 96.0; // 290px
        let swap_btn_w = 84.0;
        let max_chip_w = (row_w - right_actions_w - swap_btn_w - 24.0).max(140.0);

        ui.allocate_ui_with_layout(
            Vec2::new(row_w, 36.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;

                if let Some(info) = &app.inspect {
                    let fname = Path::new(&info.pdf_path)
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&info.pdf_path);
                    let pages_txt = format!("{}页", info.total_pages);
                    let pages_w = ui
                        .painter()
                        .layout_no_wrap(pages_txt.clone(), font_regular(12.0), p.text_muted)
                        .size()
                        .x;
                    let badge_w = 50.0;
                    // inner padding (20) + icon (15) + 3 gaps (18) + pages_w + badge_w + tiny slack (8)
                    let fixed_chip_w = 20.0 + 15.0 + 18.0 + pages_w + badge_w + 8.0;
                    let avail_name_w = (max_chip_w - fixed_chip_w).max(60.0);
                    let natural_name_w = ui
                        .painter()
                        .layout_no_wrap(fname.to_owned(), font_bold(13.0), p.text)
                        .size()
                        .x
                        + 4.0;
                    let name_w = natural_name_w.min(avail_name_w);

                    egui::Frame::new()
                        .fill(p.card)
                        .stroke(Stroke::new(1.0_f32, p.outline_variant))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                                draw_icon(
                                    ui.painter(),
                                    ir.center(),
                                    15.0,
                                    Icon::PdfFile,
                                    p.secondary,
                                );
                                ui.allocate_ui_with_layout(
                                    Vec2::new(name_w, 20.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(fname)
                                                    .font(font_bold(13.0))
                                                    .color(p.text),
                                            )
                                            .truncate(),
                                        )
                                        .on_hover_text(fname);
                                    },
                                );
                                ui.label(t_body_sm(pages_txt, p.text_muted));
                                if info.is_scanned {
                                    pill_badge(
                                        ui,
                                        "扫描版",
                                        p.tertiary_container,
                                        p.on_tertiary_container,
                                    );
                                } else {
                                    pill_badge(
                                        ui,
                                        "文字版",
                                        p.success_container,
                                        p.on_success_container,
                                    );
                                }
                            });
                        });
                } else {
                    egui::Frame::new()
                        .fill(p.card)
                        .stroke(Stroke::new(1.0_f32, p.outline_variant))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(12, 7))
                        .show(ui, |ui| {
                            ui.label(t_body_sm("未打开 PDF", p.text_muted));
                        });
                }

                if ink_button_sized(
                    ui,
                    Some(Icon::SwapHoriz),
                    "换文件",
                    BtnVariant::OutlineAccent,
                    34.0,
                    swap_btn_w,
                    p,
                )
                .clicked()
                {
                    if let Some(path) = rfd::FileDialog::new()
                        .add_filter("PDF 文件", &["pdf"])
                        .pick_file()
                    {
                        app.load_single_pdf(path, ctx, true);
                    }
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;

                    let can_write =
                        app.inspect.is_some() && !app.working_nodes.is_empty() && !app.is_busy();
                    ui.add_enabled_ui(can_write, |ui| {
                        if ink_button_sized(
                            ui,
                            Some(Icon::SaveAs),
                            "写入目录",
                            BtnVariant::Primary,
                            34.0,
                            96.0,
                            p,
                        )
                        .clicked()
                        {
                            app.trigger_write_working_nodes(ctx, false);
                        }
                        if ink_button_sized(
                            ui,
                            Some(Icon::Download),
                            "另存为",
                            BtnVariant::Outline,
                            34.0,
                            82.0,
                            p,
                        )
                        .on_hover_text("写入到新副本")
                        .clicked()
                        {
                            let suggested = app
                                .inspect
                                .as_ref()
                                .and_then(|i| Path::new(&i.pdf_path).file_stem())
                                .and_then(|s| s.to_str())
                                .map(|s| format!("{s}_toc.pdf"))
                                .unwrap_or_else(|| "output_toc.pdf".to_owned());
                            if let Some(dest) = rfd::FileDialog::new()
                                .add_filter("PDF 文件", &["pdf"])
                                .set_file_name(suggested)
                                .save_file()
                            {
                                app.trigger_write_working_nodes_to(ctx, false, Some(dest));
                            }
                        }
                    });

                    let can_auto = app.inspect.is_some() && !app.is_busy();
                    ui.add_enabled_ui(can_auto, |ui| {
                        if ink_button_sized(
                            ui,
                            Some(Icon::Sparkles),
                            "自动识别",
                            BtnVariant::SecondaryTonal,
                            34.0,
                            96.0,
                            p,
                        )
                        .clicked()
                        {
                            app.trigger_auto_recognize(ctx);
                        }
                    });
                });
            },
        );

        ui.add_space(8.0);

        // Compact zero-duplication LLM selector strip
        let default_is_off = app.config.default_llm_mode == "off";
        if default_is_off && app.llm_choice == LlmChoice::Off {
            app.llm_choice = LlmChoice::Default;
        }
        egui::Frame::new()
            .fill(p.card)
            .stroke(Stroke::new(1.0_f32, p.outline_variant))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(12, 5))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(ui.available_width().max(160.0), 26.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                        draw_icon(ui.painter(), ir.center(), 14.0, Icon::Psychology, p.secondary);
                        ui.label(t_label_md("LLM:", p.text));

                        let seg_btn = |ui: &mut Ui, selected: bool, text: &str| -> bool {
                            let var = if selected {
                                BtnVariant::NavActive
                            } else {
                                BtnVariant::Ghost
                            };
                            ink_button_sized(ui, None, text, var, 24.0, 0.0, p).clicked()
                        };

                        if default_is_off {
                            if seg_btn(ui, app.llm_choice != LlmChoice::Model, "离线") {
                                app.llm_choice = LlmChoice::Default;
                            }
                            if seg_btn(ui, app.llm_choice == LlmChoice::Model, "模型") {
                                app.llm_choice = LlmChoice::Model;
                            }
                        } else {
                            let def_lbl = format!(
                                "默认 ({})",
                                llm_mode_short_label(&app.config.default_llm_mode)
                            );
                            if seg_btn(ui, app.llm_choice == LlmChoice::Default, &def_lbl) {
                                app.llm_choice = LlmChoice::Default;
                            }
                            if seg_btn(ui, app.llm_choice == LlmChoice::Off, "离线") {
                                app.llm_choice = LlmChoice::Off;
                            }
                            if seg_btn(ui, app.llm_choice == LlmChoice::Model, "模型") {
                                app.llm_choice = LlmChoice::Model;
                            }
                        }

                        // Only show model picker when explicitly choosing a model for this run
                        if app.llm_choice == LlmChoice::Model {
                            let cur_lbl = MODEL_PRESETS
                                .get(app.model_preset_idx)
                                .map(|(_, l)| *l)
                                .unwrap_or("自定义...");
                            egui::ComboBox::from_id_salt("cmp_llm_model_combo")
                                .selected_text(
                                    RichText::new(cur_lbl).font(font_mono(12.0)).color(p.text),
                                )
                                .width(180.0)
                                .show_ui(ui, |ui| {
                                    for (i, (_, l)) in MODEL_PRESETS.iter().enumerate() {
                                        ui.selectable_value(&mut app.model_preset_idx, i, *l);
                                    }
                                });
                            if MODEL_PRESETS
                                .get(app.model_preset_idx)
                                .is_some_and(|(k, _)| k.is_empty())
                            {
                                ui.add(
                                    egui::TextEdit::singleline(&mut app.custom_model_input)
                                        .desired_width(110.0)
                                        .hint_text("模型名"),
                                );
                            }
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let go_set = ui
                                .add(
                                    egui::Label::new(t_label_md("设置", p.secondary))
                                        .sense(Sense::click()),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand);
                            if go_set.clicked() {
                                app.prev_screen = ActiveScreen::Compare;
                                app.sync_settings_from_config();
                                app.screen = ActiveScreen::Settings;
                            }
                            hairline_v(ui, 12.0, p.outline_variant);
                            ui.label(t_body_sm(app.effective_llm_summary(), p.text_muted));
                        });
                    },
                );
            });

        if let Some(err) = &app.last_error {
            ui.add_space(6.0);
            soft_card_frame(p, p.error_container, p.error)
                .inner_margin(Margin::symmetric(12, 6))
                .show(ui, |ui| {
                    ui.label(t_body_sm(err, p.on_error_container));
                });
        }

        ui.add_space(12.0);

        // Exact-rect-sliced pixel-equal 50/50 banded cards
        let used_h = ui.cursor().top() - start_y;
        let cards_h = (total_avail_h - used_h - 4.0).max(360.0);
        let avail_w = ui.available_width().max(340.0);
        let (both_rect, _) =
            ui.allocate_exact_size(Vec2::new(avail_w, cards_h), Sense::hover());

        let gap = 20.0;
        let col_w = ((both_rect.width() - gap) * 0.5).floor().max(160.0);
        let left_rect = Rect::from_min_size(both_rect.min, Vec2::new(col_w, both_rect.height()));
        let right_rect = Rect::from_min_size(
            Pos2::new(both_rect.max.x - col_w, both_rect.min.y),
            Vec2::new(col_w, both_rect.height()),
        );

        let header_h = 44.0;
        let footer_h = 48.0;
        let total_pages = app.inspect.as_ref().map(|i| i.total_pages).unwrap_or(0);

        // Paint identical banded chrome on both left and right cards
        paint_banded_card_chrome(ui.painter(), left_rect, header_h, footer_h, p.surface_low, None, p);
        paint_banded_card_chrome(ui.painter(), right_rect, header_h, footer_h, p.surface_low, None, p);

        // ---------------- LEFT CARD: 原书目录页预览 ----------------
        {
            // Header
            let lh_rect = Rect::from_min_max(
                left_rect.min,
                Pos2::new(left_rect.max.x, left_rect.min.y + header_h),
            )
            .shrink2(Vec2::new(14.0, 0.0));
            let mut lh_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(lh_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            lh_ui.spacing_mut().item_spacing.x = 7.0;
            let (ir, _) = lh_ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            draw_icon(lh_ui.painter(), ir.center(), 16.0, Icon::FindInPage, p.secondary);
            lh_ui.label(t_label_lg("原书预览", p.text));

            lh_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let can_next = total_pages > 0 && app.preview_page_num < total_pages;
                ui.add_enabled_ui(can_next, |ui| {
                    if ink_icon_button(
                        ui,
                        Icon::ChevronRight,
                        BtnVariant::Outline,
                        Vec2::splat(26.0),
                        13.0,
                        p,
                    )
                    .clicked()
                    {
                        app.set_preview_page(app.preview_page_num + 1, ctx);
                    }
                });

                if app.page_jump_editing && total_pages > 0 {
                    let output = egui::TextEdit::singleline(&mut app.page_jump_input)
                        .id_salt("compare_page_jump_input")
                        .desired_width(52.0)
                        .font(font_mono(12.5))
                        .horizontal_align(Align::Center)
                        .show(ui);
                    if app.page_jump_just_entered {
                        app.page_jump_just_entered = false;
                        output.response.request_focus();
                        let mut state = output.state;
                        let len = app.page_jump_input.chars().count();
                        state
                            .cursor
                            .set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(len),
                            )));
                        state.store(ui.ctx(), output.response.id);
                    }
                    let enter_pressed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                    let esc_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));
                    if esc_pressed {
                        app.page_jump_editing = false;
                    } else if output.response.lost_focus() {
                        if enter_pressed {
                            match app.page_jump_input.trim().parse::<usize>() {
                                Ok(pg) if (1..=total_pages).contains(&pg) => {
                                    app.set_preview_page(pg, ctx);
                                }
                                _ => {
                                    app.show_toast(
                                        format!("请输入有效页码 (1–{total_pages})"),
                                        ctx,
                                    );
                                }
                            }
                        }
                        app.page_jump_editing = false;
                    }
                } else {
                    let pg_resp = ui
                        .add(
                            egui::Label::new(t_mono_md(
                                format!(
                                    "P.{} / {}",
                                    if total_pages == 0 {
                                        0
                                    } else {
                                        app.preview_page_num
                                    },
                                    total_pages
                                ),
                                p.text,
                            ))
                            .sense(Sense::click()),
                        )
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("点击输入页码直接跳转");
                    if pg_resp.clicked() && total_pages > 0 {
                        app.page_jump_input = app.preview_page_num.to_string();
                        app.page_jump_editing = true;
                        app.page_jump_just_entered = true;
                    }
                }

                let can_prev = total_pages > 0 && app.preview_page_num > 1;
                ui.add_enabled_ui(can_prev, |ui| {
                    if ink_icon_button(
                        ui,
                        Icon::ChevronLeft,
                        BtnVariant::Outline,
                        Vec2::splat(26.0),
                        13.0,
                        p,
                    )
                    .clicked()
                    {
                        app.set_preview_page(app.preview_page_num - 1, ctx);
                    }
                });

                // Quick jump chips: 正文 & 目录
                if total_pages > 0 {
                    let body_p1 = (1 + app.working_offset).clamp(1, total_pages as i32) as usize;
                    if app.working_offset != 0 {
                        let active = app.preview_page_num == body_p1;
                        if ink_button_sized(
                            ui,
                            None,
                            "正文",
                            if active {
                                BtnVariant::NavActive
                            } else {
                                BtnVariant::Ghost
                            },
                            24.0,
                            0.0,
                            p,
                        )
                        .on_hover_text(format!("正文第 1 页 (PDF P.{body_p1})"))
                        .clicked()
                        {
                            app.set_preview_page(body_p1, ctx);
                        }
                    }
                    let toc_start = app
                        .last_auto
                        .as_ref()
                        .map(|r| r.toc_pages[0])
                        .or_else(|| app.detected_toc_pages.map(|(s, _)| s))
                        .filter(|&p0| p0 >= 1 && p0 <= total_pages);
                    if let Some(t0) = toc_start {
                        let active = app.preview_page_num == t0;
                        if ink_button_sized(
                            ui,
                            None,
                            "目录",
                            if active {
                                BtnVariant::NavActive
                            } else {
                                BtnVariant::Ghost
                            },
                            24.0,
                            0.0,
                            p,
                        )
                        .on_hover_text(format!("目录首页 (PDF P.{t0})"))
                        .clicked()
                        {
                            app.set_preview_page(t0, ctx);
                        }
                    }
                }
            });

            // Body: inner white paper sheet
            let lb_outer = Rect::from_min_max(
                Pos2::new(left_rect.min.x + 1.0, left_rect.min.y + header_h + 1.0),
                Pos2::new(left_rect.max.x - 1.0, left_rect.max.y - footer_h - 1.0),
            );
            ui.painter().rect_filled(lb_outer, CornerRadius::ZERO, p.bg);
            let sheet_rect = lb_outer.shrink2(Vec2::new(14.0, 12.0));
            ui.painter().rect(
                sheet_rect,
                CornerRadius::same(8),
                p.card,
                Stroke::new(1.0_f32, p.outline_variant),
                StrokeKind::Inside,
            );

            let sheet_inner = sheet_rect.shrink2(Vec2::new(10.0, 10.0));
            let mut lb_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(sheet_inner)
                    .layout(Layout::top_down(Align::Min)),
            );
            egui::ScrollArea::vertical()
                .id_salt("left_preview_scroll")
                .auto_shrink([false, false])
                .show(&mut lb_ui, |ui| {
                    if app.preview_loading {
                        ui.add_space(60.0);
                        ui.vertical_centered(|ui| {
                            ui.spinner();
                            ui.add_space(6.0);
                            ui.label(t_body_sm("正在加载页面预览...", p.text_muted));
                        });
                    } else if let Some(tex) = &app.preview_texture {
                        let sz = tex.size_vec2();
                        let max_w = ui.available_width().max(120.0);
                        let scale = (max_w / sz.x.max(1.0)).min(1.6);
                        ui.vertical_centered(|ui| {
                            ui.image((tex.id(), sz * scale));
                        });
                    } else if let Some(lines) = &app.preview_text_lines {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (idx, line) in lines.iter().enumerate() {
                            if let Some((lvl, title, pg)) = parse_preview_toc_line(line) {
                                let hl = if idx == 0 {
                                    p.badge_module_bg
                                } else {
                                    Color32::TRANSPARENT
                                };
                                draw_toc_leader_row(
                                    ui,
                                    title,
                                    pg,
                                    lvl,
                                    hl,
                                    false,
                                    p.text,
                                    false,
                                    p,
                                );
                            } else {
                                ui.label(t_body_sm(line, p.text));
                            }
                        }
                    } else {
                        ui.add_space(60.0);
                        ui.vertical_centered(|ui| {
                            ui.label(t_body_sm("暂无预览", p.text_muted));
                        });
                    }
                });

            // Footer: #FFEEDC offset stepper pill bar
            let lf_rect = Rect::from_min_max(
                Pos2::new(left_rect.min.x + 12.0, left_rect.max.y - footer_h + 7.0),
                Pos2::new(left_rect.max.x - 12.0, left_rect.max.y - 7.0),
            );
            ui.painter()
                .rect_filled(lf_rect, CornerRadius::same(8), p.tertiary_container);
            let mut lf_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(lf_rect.shrink2(Vec2::new(10.0, 0.0)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            lf_ui.spacing_mut().item_spacing.x = 6.0;
            let (ir, _) = lf_ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
            draw_icon(
                lf_ui.painter(),
                ir.center(),
                14.0,
                Icon::InfoCircle,
                p.on_tertiary_container,
            );
            lf_ui.label(
                RichText::new(format!(
                    "正文 P.1 = PDF P.{}",
                    (1 + app.working_offset).max(1)
                ))
                .font(font_regular(12.5))
                .color(p.on_tertiary_container),
            );

            lf_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if ink_icon_button(
                    ui,
                    Icon::Plus,
                    BtnVariant::Ghost,
                    Vec2::splat(22.0),
                    11.0,
                    p,
                )
                .clicked()
                {
                    app.adjust_working_offset(1);
                }
                let sign = if app.working_offset >= 0 { "+" } else { "" };
                ui.label(
                    RichText::new(format!("{sign}{}", app.working_offset))
                        .font(font_mono(12.5))
                        .color(p.on_tertiary_container),
                );
                if ink_icon_button(
                    ui,
                    Icon::Minus,
                    BtnVariant::Ghost,
                    Vec2::splat(22.0),
                    11.0,
                    p,
                )
                .clicked()
                {
                    app.adjust_working_offset(-1);
                }
                ui.label(
                    RichText::new("偏移")
                        .font(font_regular(12.0))
                        .color(p.on_tertiary_container),
                );
            });
        }

        // ---------------- RIGHT CARD: 待写入目录 ----------------
        {
            // Header
            let rh_rect = Rect::from_min_max(
                right_rect.min,
                Pos2::new(right_rect.max.x, right_rect.min.y + header_h),
            )
            .shrink2(Vec2::new(14.0, 0.0));
            let mut rh_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rh_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            rh_ui.spacing_mut().item_spacing.x = 7.0;
            let (ir, _) = rh_ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
            draw_icon(rh_ui.painter(), ir.center(), 16.0, Icon::BookmarkAdd, p.secondary);
            rh_ui.label(t_label_lg("目录书签", p.text));

            rh_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let edit_lbl = if app.editing_outline { "完成" } else { "编辑" };
                let edit_var = if app.editing_outline {
                    BtnVariant::Primary
                } else {
                    BtnVariant::OutlineAccent
                };
                if ink_button_sized(
                    ui,
                    Some(if app.editing_outline {
                        Icon::Check
                    } else {
                        Icon::Edit
                    }),
                    edit_lbl,
                    edit_var,
                    28.0,
                    66.0,
                    p,
                )
                .clicked()
                {
                    app.editing_outline = !app.editing_outline;
                }
                if app.working_nodes.len() > 16 {
                    ui.add(
                        egui::TextEdit::singleline(&mut app.outline_filter)
                            .desired_width(104.0)
                            .hint_text("筛选..."),
                    );
                }
            });

            // Body: inner white paper sheet
            let rb_outer = Rect::from_min_max(
                Pos2::new(right_rect.min.x + 1.0, right_rect.min.y + header_h + 1.0),
                Pos2::new(right_rect.max.x - 1.0, right_rect.max.y - footer_h - 1.0),
            );
            ui.painter().rect_filled(rb_outer, CornerRadius::ZERO, p.bg);
            let sheet_rect = rb_outer.shrink2(Vec2::new(14.0, 12.0));
            ui.painter().rect(
                sheet_rect,
                CornerRadius::same(8),
                p.card,
                Stroke::new(1.0_f32, p.outline_variant),
                StrokeKind::Inside,
            );

            let sheet_inner = sheet_rect.shrink2(Vec2::new(10.0, 10.0));
            let mut rb_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(sheet_inner)
                    .layout(Layout::top_down(Align::Min)),
            );

            let filter = app.outline_filter.trim().to_lowercase();
            let total_p_i32 = total_pages as i32;

            egui::ScrollArea::vertical()
                .id_salt("right_toc_scroll")
                .auto_shrink([false, false])
                .show(&mut rb_ui, |ui| {
                    if app.editing_outline {
                        // Compact edit toolbar: [+ 新增] | [导入 .txt] | [导出 .txt]
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            if ink_button_sized(
                                ui,
                                Some(Icon::Plus),
                                "新增",
                                BtnVariant::OutlineAccent,
                                26.0,
                                0.0,
                                p,
                            )
                            .clicked()
                            {
                                app.working_nodes.push(pdftools_core::models::TocNode {
                                    level: 1,
                                    title: "新章节".to_owned(),
                                    pdf_page: app.preview_page_num.max(1) as i32,
                                    is_absolute: true,
                                    ..Default::default()
                                });
                            }
                            if ink_button_sized(
                                ui,
                                Some(Icon::UploadFile),
                                "导入 .txt",
                                BtnVariant::OutlineSubtle,
                                26.0,
                                0.0,
                                p,
                            )
                            .on_hover_text("支持 level\\ttitle\\tpage 或缩进目录文本")
                            .clicked()
                            {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("目录文本", &["txt", "tsv", "md"])
                                    .pick_file()
                                {
                                    if let Err(e) = app.import_toc_txt(&path) {
                                        app.last_error = Some(e);
                                    }
                                }
                            }
                            if !app.working_nodes.is_empty()
                                && ink_button_sized(
                                    ui,
                                    Some(Icon::Download),
                                    "导出 .txt",
                                    BtnVariant::OutlineSubtle,
                                    26.0,
                                    0.0,
                                    p,
                                )
                                .on_hover_text("导出当前目录为制表符分隔的 .txt 文件")
                                .clicked()
                            {
                                let suggested = app
                                    .inspect
                                    .as_ref()
                                    .and_then(|i| Path::new(&i.pdf_path).file_stem())
                                    .and_then(|s| s.to_str())
                                    .map(|s| format!("{s}_toc.txt"))
                                    .unwrap_or_else(|| "outline.txt".to_owned());
                                if let Some(dest) = rfd::FileDialog::new()
                                    .add_filter("目录文本", &["txt"])
                                    .set_file_name(suggested)
                                    .save_file()
                                {
                                    match app.export_toc_txt(&dest) {
                                        Ok(n) => {
                                            app.write_banner =
                                                Some(format!("已导出 {n} 条目录文本"));
                                        }
                                        Err(e) => app.last_error = Some(e),
                                    }
                                }
                            }
                        });
                        ui.add_space(4.0);
                        hairline_h(ui, p.outline_variant);
                        ui.add_space(4.0);

                        if app.working_nodes.is_empty() {
                            ui.add_space(48.0);
                            ui.vertical_centered(|ui| {
                                ui.label(t_body_sm("暂无目录条目，可点击上方「新增」或「导入 .txt」", p.text_muted));
                            });
                            return;
                        }

                        let total_nodes = app.working_nodes.len();
                        let mut del_idx: Option<usize> = None;
                        let mut swap_pair: Option<(usize, usize)> = None;
                        for (i, node) in app.working_nodes.iter_mut().enumerate() {
                            if !filter.is_empty() && !node.title.to_lowercase().contains(&filter) {
                                continue;
                            }
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.add_enabled_ui(i > 0, |ui| {
                                    if ink_icon_button(
                                        ui,
                                        Icon::ArrowUp,
                                        BtnVariant::Ghost,
                                        Vec2::splat(20.0),
                                        11.0,
                                        p,
                                    )
                                    .on_hover_text("上移")
                                    .clicked()
                                    {
                                        swap_pair = Some((i, i - 1));
                                    }
                                });
                                ui.add_enabled_ui(i + 1 < total_nodes, |ui| {
                                    if ink_icon_button(
                                        ui,
                                        Icon::ArrowDown,
                                        BtnVariant::Ghost,
                                        Vec2::splat(20.0),
                                        11.0,
                                        p,
                                    )
                                    .on_hover_text("下移")
                                    .clicked()
                                    {
                                        swap_pair = Some((i, i + 1));
                                    }
                                });
                                ui.add_enabled_ui(node.level > 1, |ui| {
                                    if ink_icon_button(
                                        ui,
                                        Icon::ChevronLeft,
                                        BtnVariant::Ghost,
                                        Vec2::splat(18.0),
                                        10.0,
                                        p,
                                    )
                                    .on_hover_text("升级层级 (H-)")
                                    .clicked()
                                    {
                                        node.level = node.level.saturating_sub(1).max(1);
                                    }
                                });
                                let tag = format!("H{}", node.level.clamp(1, 5));
                                let (tbg, tfg) = if node.level <= 1 {
                                    (p.primary_container, p.secondary)
                                } else {
                                    (p.surface_container, p.text_muted)
                                };
                                tag_badge_sm(ui, &tag, tbg, tfg);
                                ui.add_enabled_ui(node.level < 5, |ui| {
                                    if ink_icon_button(
                                        ui,
                                        Icon::ChevronRight,
                                        BtnVariant::Ghost,
                                        Vec2::splat(18.0),
                                        10.0,
                                        p,
                                    )
                                    .on_hover_text("降级层级 (H+)")
                                    .clicked()
                                    {
                                        node.level = (node.level + 1).min(5);
                                    }
                                });
                                ui.add(
                                    egui::TextEdit::singleline(&mut node.title)
                                        .desired_width((ui.available_width() - 88.0).max(76.0)),
                                );
                                ui.add(
                                    egui::DragValue::new(&mut node.pdf_page)
                                        .range(1..=total_p_i32.max(9999))
                                        .prefix("P."),
                                );
                                if ink_icon_button(
                                    ui,
                                    Icon::Close,
                                    BtnVariant::Ghost,
                                    Vec2::splat(20.0),
                                    10.0,
                                    p,
                                )
                                .on_hover_text("删除此条目")
                                .clicked()
                                {
                                    del_idx = Some(i);
                                }
                            });
                        }
                        if let Some((a, b)) = swap_pair {
                            app.working_nodes.swap(a, b);
                        }
                        if let Some(i) = del_idx {
                            app.working_nodes.remove(i);
                        }
                    } else {
                        if app.working_nodes.is_empty() {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                ui.label(t_body_sm("暂无目录，点击「自动识别」或「编辑」手动添加", p.text_muted));
                            });
                            return;
                        }
                        ui.spacing_mut().item_spacing.y = 2.0;
                        let mut prev_pdf = 0i32;
                        let mut jump_target: Option<usize> = None;
                        for node in &app.working_nodes {
                            let is_bad = (total_p_i32 > 0
                                && (node.pdf_page < 1 || node.pdf_page > total_p_i32))
                                || (!node.is_roman
                                    && node.pdf_page > 0
                                    && node.pdf_page < prev_pdf);
                            if node.pdf_page >= 1 && !node.is_roman {
                                prev_pdf = node.pdf_page;
                            }
                            if !filter.is_empty() && !node.title.to_lowercase().contains(&filter) {
                                continue;
                            }
                            let is_current_page =
                                node.pdf_page > 0 && node.pdf_page as usize == app.preview_page_num;
                            let page_txt = format!("P.{}", node.pdf_page);
                            let page_col = if is_bad { p.error } else { p.secondary };
                            let row_bg = if is_bad {
                                p.tertiary_container
                            } else if is_current_page {
                                p.badge_module_bg
                            } else {
                                Color32::TRANSPARENT
                            };
                            let resp = draw_toc_leader_row(
                                ui,
                                &node.title,
                                &page_txt,
                                node.level,
                                row_bg,
                                is_current_page && !is_bad,
                                page_col,
                                true,
                                p,
                            )
                            .on_hover_text(format!("点击预览该页 (PDF 第 {} 页)", node.pdf_page));
                            if resp.clicked() && node.pdf_page >= 1 {
                                jump_target = Some(node.pdf_page as usize);
                            }
                        }
                        if let Some(pg) = jump_target {
                            app.set_preview_page(pg, ctx);
                        }
                    }
                });

            // Footer: status pill / optional 强制写入 / real telemetry / 共 N 项
            let rf_rect = Rect::from_min_max(
                Pos2::new(right_rect.min.x + 12.0, right_rect.max.y - footer_h + 7.0),
                Pos2::new(right_rect.max.x - 12.0, right_rect.max.y - 7.0),
            );
            ui.painter().rect(
                rf_rect,
                CornerRadius::same(8),
                p.surface_low,
                Stroke::new(1.0_f32, p.outline_variant),
                StrokeKind::Inside,
            );
            let mut rf_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rf_rect.shrink2(Vec2::new(10.0, 0.0)))
                    .layout(Layout::left_to_right(Align::Center)),
            );
            rf_ui.spacing_mut().item_spacing.x = 6.0;

            let mut do_force_write = false;
            if let Some(res) = &app.last_auto {
                let (badge, bg, fg) = match res.status.as_str() {
                    "written" => ("已写入", p.success_container, p.on_success_container),
                    "dry_run" => ("就绪", p.primary_container, p.on_primary_container),
                    s if s.starts_with("aborted_") => {
                        ("有警告", p.tertiary_container, p.on_tertiary_container)
                    }
                    _ => (res.status.as_str(), p.surface_container, p.text_muted),
                };
                pill_badge(&mut rf_ui, badge, bg, fg);
                if res.status.starts_with("aborted_")
                    && ink_button_sized(
                        &mut rf_ui,
                        None,
                        "强制写入",
                        BtnVariant::OutlineAccent,
                        24.0,
                        0.0,
                        p,
                    )
                    .clicked()
                {
                    do_force_write = true;
                }

                // Real compact ASCII recognition telemetry
                let mut parts: Vec<String> = Vec::new();
                if res.toc_pages[0] > 0 && res.toc_pages[1] >= res.toc_pages[0] {
                    parts.push(format!("P.{}-{}", res.toc_pages[0], res.toc_pages[1]));
                }
                if res.verification.sampled_anchors > 0 {
                    parts.push(format!(
                        "{}/{}",
                        res.verification.matched_anchors, res.verification.sampled_anchors
                    ));
                } else if let Some(&top_v) = res.offset.votes.values().max() {
                    if top_v > 0 {
                        parts.push(format!("v{top_v}"));
                    }
                }
                if res.elapsed_ms > 0.0 {
                    parts.push(format!("{:.0}ms", res.elapsed_ms));
                }
                if res.ocr_pages_count > 0 {
                    parts.push("OCR".to_owned());
                }
                if res.llm_used {
                    parts.push("LLM".to_owned());
                }
                if !parts.is_empty() {
                    let info_w = (rf_ui.available_width() - 64.0).max(40.0);
                    rf_ui.allocate_ui_with_layout(
                        Vec2::new(info_w, 20.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(t_mono_sm(parts.join(" · "), p.text_muted))
                                    .truncate(),
                            );
                        },
                    );
                }
            } else if let Some(msg) = &app.write_banner {
                pill_badge(&mut rf_ui, msg, p.success_container, p.on_success_container);
            }
            if do_force_write {
                app.trigger_write_working_nodes(ctx, true);
            }

            rf_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(t_body_sm(
                    format!("共 {} 项", app.working_nodes.len()),
                    p.text_muted,
                ));
            });
        }
    });
}

// ============================================================================
// Screen 5: Batch (1024px centered, outer ScrollArea)
// ============================================================================

pub fn render_batch(app: &mut InkMarkApp, ui: &mut Ui, ctx: &egui::Context, p: InkPalette) {
    let time = ui.input(|i| i.time);
    if app.batch_running {
        ctx.request_repaint();
    }

    let total = app.batch_items.len();
    let done_written = app
        .batch_items
        .iter()
        .filter(|i| matches!(i.status, BatchStatus::Written))
        .count();
    let done_skipped = app
        .batch_items
        .iter()
        .filter(|i| matches!(i.status, BatchStatus::Skipped))
        .count();
    let done_failed = app
        .batch_items
        .iter()
        .filter(|i| matches!(i.status, BatchStatus::Failed(_)))
        .count();
    let finished = done_written + done_skipped + done_failed;
    let active_info: Option<(usize, String, String, f32)> = app
        .batch_items
        .iter()
        .enumerate()
        .find(|(_, it)| matches!(it.status, BatchStatus::Running))
        .map(|(i, it)| (i, it.name.clone(), it.detail.clone(), it.progress.clamp(0.0, 1.0)));
    let active_prog = active_info.as_ref().map(|t| t.3).unwrap_or(0.0);
    let raw_overall_frac = if total > 0 {
        ((finished as f32 + active_prog) / total as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let smooth_overall_frac = ctx.animate_value_with_time(
        egui::Id::new("inkmark_batch_overall_progress"),
        raw_overall_frac,
        0.25,
    );
    let live_elapsed_s = if let Some(started) = app.batch_started_at {
        started.elapsed().as_secs_f64() + (app.batch_items.iter().map(|i| i.elapsed_ms).sum::<f64>() / 1000.0)
            * if app.is_demo_mode() { 1.0 } else { 0.0 }
    } else {
        app.batch_items.iter().map(|i| i.elapsed_ms).sum::<f64>() / 1000.0
    };
    let total_bookmarks: usize = app.batch_items.iter().map(|i| i.bookmarks).sum();
    let total_tokens: u64 = app.batch_items.iter().map(|i| i.llm_tokens).sum();
    let total_ms: f64 = app.batch_items.iter().map(|i| i.elapsed_ms).sum();
    let avg_s = if finished > 0 {
        (total_ms / finished as f64) / 1000.0
    } else {
        0.0
    };
    let success_rate = if finished > 0 {
        (done_written + done_skipped) as f32 / finished as f32
    } else {
        0.0
    };

    let llm_used_cnt = app.batch_items.iter().filter(|i| i.used_llm).count();
    let ocr_used_cnt = app
        .batch_items
        .iter()
        .filter(|i| i.used_ocr || i.ocr_pages > 0)
        .count();
    let rule_only_cnt = finished.saturating_sub(llm_used_cnt.max(ocr_used_cnt));
    let eng_sum = (rule_only_cnt + llm_used_cnt + ocr_used_cnt).max(1) as f32;
    let (rule_pct, llm_pct, ocr_pct) = if finished > 0 {
        (
            rule_only_cnt as f32 / eng_sum,
            llm_used_cnt as f32 / eng_sum,
            ocr_used_cnt as f32 / eng_sum,
        )
    } else {
        (0.0, 0.0, 0.0)
    };

    // Real anchor hit rate & verification confidence computed strictly from BatchItem data
    let total_matched: usize = app.batch_items.iter().map(|i| i.matched_anchors).sum();
    let total_sampled: usize = app.batch_items.iter().map(|i| i.sampled_anchors).sum();
    let high_conf_cnt = app
        .batch_items
        .iter()
        .filter(|i| matches!(i.status, BatchStatus::Written) && i.confidence == "high")
        .count();
    let ok_conf_cnt = app
        .batch_items
        .iter()
        .filter(|i| {
            matches!(i.status, BatchStatus::Written)
                && matches!(i.confidence.as_str(), "high" | "medium")
        })
        .count();
    let nested_books_cnt = app
        .batch_items
        .iter()
        .filter(|i| matches!(i.status, BatchStatus::Written) && i.has_nested_levels)
        .count();

    let anchor_hit_frac = if total_sampled > 0 {
        total_matched as f32 / total_sampled as f32
    } else if done_written > 0 {
        high_conf_cnt as f32 / done_written as f32
    } else {
        0.0
    };
    let cal_denom = done_written + done_failed;
    let cal_ok = if ok_conf_cnt > 0 { ok_conf_cnt } else { done_written };
    let cal_frac = if cal_denom > 0 {
        cal_ok as f32 / cal_denom as f32
    } else {
        0.0
    };
    let nested_frac = if done_written > 0 {
        nested_books_cnt as f32 / done_written as f32
    } else {
        0.0
    };

    let total_avail_h = ui.available_height();
    egui::ScrollArea::vertical()
        .id_salt("batch_outer_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            centered_container(ui, 1024.0, |ui| {
                let start_y = ui.cursor().top();
                // Stage header: single 36px vertically centered row (fits cleanly at 860px)
                let hdr_w = ui.available_width().max(160.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(hdr_w, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(t_headline_md("批量写入", p.text));
                        let (st_ic, st_txt, st_bg, st_fg) = if app.batch_running {
                            (
                                Icon::SyncSpin((time * 4.0) as f32),
                                "处理中",
                                p.primary_container,
                                p.on_primary_container,
                            )
                        } else if total > 0 && finished == total {
                            (
                                Icon::CheckCircle,
                                "已完成",
                                p.success_container,
                                p.on_success_container,
                            )
                        } else {
                            (
                                Icon::CircleOutline,
                                "就绪",
                                p.surface_container,
                                p.text_muted,
                            )
                        };
                        pill_badge_icon(ui, st_ic, st_txt, st_bg, st_fg);
                        if !app.batch_id.is_empty() && hdr_w >= 860.0 {
                            ui.label(t_mono_sm(&app.batch_id, p.text_muted));
                        }

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if app.batch_running {
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::Close),
                                    "停止",
                                    BtnVariant::Outline,
                                    34.0,
                                    76.0,
                                    p,
                                )
                                .clicked()
                                {
                                    app.cancel_batch();
                                }
                            } else {
                                ui.add_enabled_ui(total > 0, |ui| {
                                    if ink_button_sized(
                                        ui,
                                        Some(Icon::Bolt),
                                        "开始",
                                        BtnVariant::Primary,
                                        34.0,
                                        76.0,
                                        p,
                                    )
                                    .clicked()
                                    {
                                        app.start_batch(ctx);
                                    }
                                });
                                if done_failed > 0
                                    && ink_button_sized(
                                        ui,
                                        Some(Icon::Refresh),
                                        "重试",
                                        BtnVariant::OutlineAccent,
                                        34.0,
                                        72.0,
                                        p,
                                    )
                                    .clicked()
                                {
                                    app.retry_failed_batch(ctx);
                                }
                            }
                            if ink_button_sized(
                                ui,
                                Some(Icon::Library),
                                "Zotero",
                                BtnVariant::OutlineSubtle,
                                34.0,
                                78.0,
                                p,
                            )
                            .on_hover_text("从 Zotero 添加")
                            .clicked()
                            {
                                app.screen = ActiveScreen::Zotero;
                                if app.zotero_items.is_empty()
                                    && !app.zotero_loading
                                    && !app.is_demo_mode()
                                {
                                    app.trigger_zotero_scan(ctx);
                                }
                            }
                            if ink_button_sized(
                                ui,
                                Some(Icon::FolderOpen),
                                "文件夹",
                                BtnVariant::Outline,
                                34.0,
                                82.0,
                                p,
                            )
                            .on_hover_text("导入文件夹内全部 PDF")
                            .clicked()
                            {
                                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                    app.add_batch_folder(&dir);
                                }
                            }
                            if ink_button_sized(
                                ui,
                                Some(Icon::Plus),
                                "添加文件",
                                BtnVariant::Outline,
                                34.0,
                                92.0,
                                p,
                            )
                            .clicked()
                            {
                                if let Some(paths) = rfd::FileDialog::new()
                                    .add_filter("PDF 文件", &["pdf"])
                                    .pick_files()
                                {
                                    app.add_batch_files(paths);
                                }
                            }
                        });
                    },
                );

                if let Some((msg, ok)) = &app.batch_notice {
                    ui.add_space(6.0);
                    let (bg, fg, bd) = if *ok {
                        (p.success_container, p.on_success_container, p.success)
                    } else {
                        (p.tertiary_container, p.on_tertiary_container, p.tertiary)
                    };
                    soft_card_frame(p, bg, bd)
                        .inner_margin(Margin::symmetric(12, 5))
                        .show(ui, |ui| {
                            ui.label(t_body_sm(msg, fg));
                        });
                }

                ui.add_space(8.0);

                // Animated Overall Batch Progress Card (shown whenever queue is non-empty)
                if total > 0 {
                    let all_done = !app.batch_running && finished == total;
                    let pct_int = (smooth_overall_frac * 100.0).round() as i32;
                    let bar_fill = if all_done && done_failed == 0 {
                        p.success
                    } else if app.batch_running {
                        p.secondary
                    } else {
                        p.primary
                    };

                    card_frame(p)
                        .inner_margin(Margin::symmetric(16, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width().max(160.0));
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if app.batch_running {
                                    let (ir, _) =
                                        ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                    draw_icon(
                                        ui.painter(),
                                        ir.center(),
                                        16.0,
                                        Icon::SyncSpin((time * 4.5) as f32),
                                        p.secondary,
                                    );
                                    if let Some((a_idx, ref name, ref detail, _)) = active_info {
                                        let stage_txt = format!(
                                            "({}/{total}) {name} · {detail}",
                                            a_idx + 1,
                                        );
                                        let max_lbl_w = (ui.available_width() - 180.0).max(120.0);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(max_lbl_w, 20.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(t_label_md(&stage_txt, p.text))
                                                        .truncate(),
                                                )
                                                .on_hover_text(&stage_txt);
                                            },
                                        );
                                    } else {
                                        ui.label(t_label_md("处理中...", p.text));
                                    }
                                } else if all_done {
                                    let (ir, _) =
                                        ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                    let ic = if done_failed > 0 {
                                        Icon::InfoCircle
                                    } else {
                                        Icon::CheckCircle
                                    };
                                    let col = if done_failed > 0 { p.error } else { p.success };
                                    draw_icon(ui.painter(), ir.center(), 16.0, ic, col);
                                    ui.label(t_label_md(
                                        format!("已完成 {finished}/{total}"),
                                        p.text,
                                    ));
                                } else {
                                    let (ir, _) =
                                        ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                    draw_icon(
                                        ui.painter(),
                                        ir.center(),
                                        16.0,
                                        Icon::Bolt,
                                        p.secondary,
                                    );
                                    ui.label(t_label_md(format!("待处理 {total} 本"), p.text_muted));
                                }

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    ui.label(
                                        RichText::new(format!("{pct_int}%"))
                                            .font(font_mono(14.0))
                                            .color(bar_fill),
                                    );
                                    if app.batch_running || finished > 0 {
                                        ui.label(t_mono_sm(
                                            format!("{finished}/{total} · {:.1}s", live_elapsed_s),
                                            p.text_muted,
                                        ));
                                    }
                                });
                            });

                            ui.add_space(5.0);
                            if app.batch_running {
                                progress_bar_shimmer(
                                    ui,
                                    smooth_overall_frac.max(0.03),
                                    bar_fill,
                                    p.surface_container,
                                    6.0,
                                    time,
                                );
                            } else {
                                progress_bar(
                                    ui,
                                    smooth_overall_frac,
                                    bar_fill,
                                    p.surface_container,
                                    6.0,
                                );
                            }
                        });

                    ui.add_space(8.0);
                }

                // 4 Compact Equal-Height 78px KPI Cards (flush right edge, zero verbose fluff)
                let gap = 14.0;
                let kpi_total_w = ui.available_width().max(240.0);
                let base_kpi_w = ((kpi_total_w - gap * 3.0) / 4.0).floor().max(110.0);
                let kpi_h = 78.0;
                let (kpi_strip, _) = ui.allocate_exact_size(
                    Vec2::new(kpi_total_w, kpi_h),
                    Sense::hover(),
                );

                let kpis = [
                    ("文件数", format!("{finished} / {total}"), Icon::TaskAlt, p.success),
                    ("写入书签", format!("{total_bookmarks}"), Icon::Bookmarks, p.secondary),
                    ("单本耗时", format!("{avg_s:.2}s"), Icon::Speed, p.secondary),
                    (
                        "校验命中",
                        if total_sampled > 0 || done_written > 0 {
                            format!("{:.1}%", anchor_hit_frac * 100.0)
                        } else {
                            "—".to_owned()
                        },
                        Icon::Psychology,
                        p.secondary,
                    ),
                ];

                for (idx, (title, value, icon, ic_col)) in kpis.iter().enumerate() {
                    let x = kpi_strip.min.x + idx as f32 * (base_kpi_w + gap);
                    let w = if idx == 3 {
                        (kpi_strip.max.x - x).max(110.0)
                    } else {
                        base_kpi_w
                    };
                    let kr = Rect::from_min_size(Pos2::new(x, kpi_strip.min.y), Vec2::new(w, kpi_h));
                    ui.painter().rect(
                        kr,
                        CornerRadius::same(12),
                        p.card,
                        Stroke::new(1.0_f32, p.outline_variant),
                        StrokeKind::Inside,
                    );
                    let inner = kr.shrink2(Vec2::new(14.0, 12.0));
                    let mut kui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(inner)
                            .layout(Layout::top_down(Align::Min)),
                    );
                    kui.spacing_mut().item_spacing.y = 4.0;
                    kui.horizontal(|ui| {
                        ui.label(t_label_md(*title, p.text_muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            draw_icon(ui.painter(), ir.center(), 16.0, *icon, *ic_col);
                        });
                    });
                    kui.label(t_headline_lg(value, p.text));
                }

                ui.add_space(10.0);

                // 2 Equal-Height Banded Cards (50/50, fills viewport cleanly without clipping)
                let col_gap = 16.0;
                let pair_w = ui.available_width().max(340.0);
                let col_w = ((pair_w - col_gap) * 0.5).floor().max(160.0);
                let used_h = ui.cursor().top() - start_y;
                let panel_h = (total_avail_h - used_h - 14.0).max(416.0);
                let (pair_rect, _) = ui.allocate_exact_size(
                    Vec2::new(pair_w, panel_h),
                    Sense::hover(),
                );
                let left_rect = Rect::from_min_size(pair_rect.min, Vec2::new(col_w, panel_h));
                let right_rect = Rect::from_min_size(
                    Pos2::new(pair_rect.max.x - col_w, pair_rect.min.y),
                    Vec2::new(col_w, panel_h),
                );
                let hdr_h = 40.0;
                let ftr_h = 36.0;

                paint_banded_card_chrome(
                    ui.painter(),
                    left_rect,
                    hdr_h,
                    ftr_h,
                    p.surface_low,
                    Some(p.surface_low),
                    p,
                );
                paint_banded_card_chrome(
                    ui.painter(),
                    right_rect,
                    hdr_h,
                    ftr_h,
                    p.surface_low,
                    Some(p.surface_low),
                    p,
                );

                // ---- Left Banded Card: 处理队列 ----
                {
                    let lh = Rect::from_min_max(
                        left_rect.min,
                        Pos2::new(left_rect.max.x, left_rect.min.y + hdr_h),
                    )
                    .shrink2(Vec2::new(16.0, 0.0));
                    let mut lhui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(lh)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    lhui.spacing_mut().item_spacing.x = 7.0;
                    let (ir, _) = lhui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    draw_icon(lhui.painter(), ir.center(), 16.0, Icon::ListAlt, p.secondary);
                    lhui.label(t_label_lg("处理队列", p.text));
                    lhui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(t_body_sm(format!("{total} 本"), p.text_muted));
                    });

                    let lb = Rect::from_min_max(
                        Pos2::new(left_rect.min.x + 1.0, left_rect.min.y + hdr_h + 1.0),
                        Pos2::new(left_rect.max.x - 1.0, left_rect.max.y - ftr_h - 1.0),
                    );
                    let mut lbui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(lb.shrink2(Vec2::new(14.0, 6.0)))
                            .layout(Layout::top_down(Align::Min)),
                    );
                    let mut del_idx: Option<usize> = None;
                    let mut open_in_compare: Option<PathBuf> = None;
                    egui::ScrollArea::vertical()
                        .id_salt("batch_queue_scroll")
                        .auto_shrink([false, false])
                        .show(&mut lbui, |ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            if app.batch_items.is_empty() {
                                ui.add_space(60.0);
                                ui.vertical_centered(|ui| {
                                    ui.label(t_body_sm("队列为空", p.text_muted));
                                });
                                return;
                            }
                            for (idx, item) in app.batch_items.iter().enumerate() {
                                if idx > 0 {
                                    hairline_h(
                                        ui,
                                        Color32::from_rgba_unmultiplied(
                                            p.outline_variant.r(),
                                            p.outline_variant.g(),
                                            p.outline_variant.b(),
                                            130,
                                        ),
                                    );
                                }
                                let is_running = matches!(item.status, BatchStatus::Running);
                                let row_h = if is_running { 54.0 } else { 38.0 };
                                let row_w = ui.available_width().max(120.0);
                                let (row_rect, row_resp) =
                                    ui.allocate_exact_size(Vec2::new(row_w, row_h), Sense::hover());

                                if is_running {
                                    ui.painter().rect_filled(
                                        row_rect,
                                        CornerRadius::same(8),
                                        p.tile_tint,
                                    );
                                    let pulse = ((time * 3.0).sin() * 0.5 + 0.5) as f32;
                                    let accent_a = (150.0 + pulse * 105.0) as u8;
                                    let accent = Color32::from_rgba_unmultiplied(
                                        p.secondary.r(),
                                        p.secondary.g(),
                                        p.secondary.b(),
                                        accent_a,
                                    );
                                    let bar_r = Rect::from_min_size(
                                        Pos2::new(row_rect.left() + 2.0, row_rect.top() + 6.0),
                                        Vec2::new(3.0, row_rect.height() - 12.0),
                                    );
                                    ui.painter()
                                        .rect_filled(bar_r, CornerRadius::same(2), accent);
                                } else if row_resp.hovered() {
                                    ui.painter().rect_filled(
                                        row_rect,
                                        CornerRadius::same(6),
                                        p.surface_low,
                                    );
                                }

                                let inner_row = row_rect.shrink2(Vec2::new(if is_running { 10.0 } else { 2.0 }, 5.0));
                                let mut row_ui = ui.new_child(
                                    egui::UiBuilder::new()
                                        .max_rect(inner_row)
                                        .layout(Layout::top_down(Align::Min)),
                                );
                                row_ui.spacing_mut().item_spacing.y = 5.0;

                                row_ui.horizontal(|ui| {
                                    let right_w = if is_running {
                                        108.0
                                    } else if app.batch_running {
                                        112.0
                                    } else {
                                        136.0
                                    };
                                    let left_w = (ui.available_width() - right_w).max(110.0);
                                    let click_resp = ui
                                        .allocate_ui_with_layout(
                                            Vec2::new(left_w, 32.0),
                                            Layout::top_down(Align::Min),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.y = 1.0;
                                                let r1 = ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&item.name)
                                                            .font(font_bold(13.0))
                                                            .color(if is_running {
                                                                p.secondary
                                                            } else {
                                                                p.text
                                                            }),
                                                    )
                                                    .truncate()
                                                    .sense(Sense::click()),
                                                );
                                                let r2 = ui.add(
                                                    egui::Label::new(t_body_sm(
                                                        &item.detail,
                                                        if is_running {
                                                            p.secondary
                                                        } else {
                                                            p.text_muted
                                                        },
                                                    ))
                                                    .truncate()
                                                    .sense(Sense::click()),
                                                );
                                                r1.union(r2)
                                            },
                                        )
                                        .inner
                                        .on_hover_cursor(CursorIcon::PointingHand)
                                        .on_hover_text(&item.name);
                                    if click_resp.clicked() && !app.batch_running {
                                        open_in_compare = Some(item.path.clone());
                                    }

                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        if !app.batch_running
                                            && ink_icon_button(
                                                ui,
                                                Icon::Close,
                                                BtnVariant::Ghost,
                                                Vec2::splat(20.0),
                                                10.0,
                                                p,
                                            )
                                            .clicked()
                                        {
                                            del_idx = Some(idx);
                                        }
                                        if is_running {
                                            let p_pct = (item.progress * 100.0).round() as i32;
                                            pill_badge_icon(
                                                ui,
                                                Icon::SyncSpin((time * 5.0) as f32),
                                                &format!("{p_pct}%"),
                                                p.primary_container,
                                                p.on_primary_container,
                                            );
                                        } else {
                                            let (lbl, bg, fg) = match &item.status {
                                                BatchStatus::Pending => {
                                                    ("等待", p.surface_container, p.text_muted)
                                                }
                                                BatchStatus::Running => (
                                                    "处理中",
                                                    p.primary_container,
                                                    p.on_primary_container,
                                                ),
                                                BatchStatus::Written => (
                                                    "已写入",
                                                    p.success_container,
                                                    p.on_success_container,
                                                ),
                                                BatchStatus::Skipped => (
                                                    "跳过",
                                                    p.primary_container,
                                                    p.on_primary_container,
                                                ),
                                                BatchStatus::Failed(_) => {
                                                    ("失败", p.error_container, p.on_error_container)
                                                }
                                            };
                                            pill_badge(ui, lbl, bg, fg);
                                            if item.elapsed_ms > 0.0 {
                                                ui.label(t_mono_sm(
                                                    format!("{:.1}s", item.elapsed_ms / 1000.0),
                                                    p.text_muted,
                                                ));
                                            }
                                        }
                                    });
                                });

                                if is_running {
                                    let item_smooth = ctx.animate_value_with_time(
                                        egui::Id::new(("inkmark_batch_item_prog", idx)),
                                        item.progress.clamp(0.05, 1.0),
                                        0.2,
                                    );
                                    progress_bar_shimmer(
                                        &mut row_ui,
                                        item_smooth,
                                        p.secondary,
                                        p.primary_container,
                                        4.0,
                                        time,
                                    );
                                }
                            }
                        });
                    if let Some(i) = del_idx {
                        app.batch_items.remove(i);
                    }
                    if let Some(path) = open_in_compare {
                        if path.exists() {
                            app.load_single_pdf(path, ctx, true);
                        } else {
                            app.screen = ActiveScreen::Compare;
                        }
                    }

                    // Left footer band
                    let lf = Rect::from_min_max(
                        Pos2::new(left_rect.min.x, left_rect.max.y - ftr_h),
                        left_rect.max,
                    )
                    .shrink2(Vec2::new(14.0, 0.0));
                    let mut lfui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(lf)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    let out_dir = app
                        .batch_items
                        .first()
                        .and_then(|it| it.path.parent())
                        .map(|d| d.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "同目录输出".to_owned());
                    let dir_w = (lfui.available_width() - 80.0).max(80.0);
                    lfui.allocate_ui_with_layout(
                        Vec2::new(dir_w, 20.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.add(
                                egui::Label::new(t_body_sm(&out_dir, p.text_muted)).truncate(),
                            )
                            .on_hover_text(&out_dir);
                        },
                    );
                    lfui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(t_mono_sm(format!("{finished}/{total}"), p.secondary));
                    });
                }

                // ---- Right Banded Card: 处理统计 ----
                {
                    let rh = Rect::from_min_max(
                        right_rect.min,
                        Pos2::new(right_rect.max.x, right_rect.min.y + hdr_h),
                    )
                    .shrink2(Vec2::new(16.0, 0.0));
                    let mut rhui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(rh)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    rhui.spacing_mut().item_spacing.x = 7.0;
                    let (ir, _) = rhui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                    draw_icon(rhui.painter(), ir.center(), 16.0, Icon::Analytics, p.secondary);
                    rhui.label(t_label_lg("处理统计", p.text));
                    rhui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(t_mono_sm(format!("{live_elapsed_s:.1}s"), p.text_muted));
                    });

                    let rb = Rect::from_min_max(
                        Pos2::new(right_rect.min.x + 1.0, right_rect.min.y + hdr_h + 1.0),
                        Pos2::new(right_rect.max.x - 1.0, right_rect.max.y - ftr_h - 1.0),
                    );
                    let mut rbui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(rb.shrink2(Vec2::new(16.0, 8.0)))
                            .layout(Layout::top_down(Align::Min)),
                    );
                    rbui.set_clip_rect(rb);
                    rbui.spacing_mut().item_spacing.y = 2.0;

                    // Top completion rate + multi-segment bar
                    rbui.horizontal(|ui| {
                        ui.label(t_label_lg("完成率", p.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let col = if done_failed > 0 { p.error } else { p.success };
                            ui.label(t_headline_md(
                                format!("{:.0}%", success_rate * 100.0),
                                col,
                            ));
                        });
                    });
                    rbui.add_space(2.0);
                    let denom = total.max(1) as f32;
                    segmented_progress_bar(
                        &mut rbui,
                        &[
                            (done_written as f32 / denom, p.success),
                            (done_skipped as f32 / denom, p.secondary),
                            (done_failed as f32 / denom, p.error),
                        ],
                        p.surface_container,
                        6.0,
                    );
                    rbui.add_space(2.0);
                    rbui.horizontal(|ui| {
                        ui.label(t_body_sm(format!("写入 {done_written}"), p.text_muted));
                        ui.add_space(10.0);
                        ui.label(t_body_sm(format!("跳过 {done_skipped}"), p.text_muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(t_body_sm(format!("失败 {done_failed}"), p.text_muted));
                        });
                    });

                    rbui.add_space(5.0);
                    hairline_h(&mut rbui, p.outline_variant);
                    rbui.add_space(5.0);

                    // Metric rows (compact 4px spacing so all 4 + 3-col grid fit cleanly inside 376px card)
                    let metric_row = |ui: &mut Ui, label: &str, right_txt: String, frac: f32, col: Color32| {
                        ui.horizontal(|ui| {
                            ui.label(t_body_sm(label, p.text));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(t_mono_sm(right_txt, p.text));
                            });
                        });
                        ui.add_space(2.0);
                        progress_bar(ui, frac, col, p.surface_container, 5.0);
                        ui.add_space(4.0);
                    };

                    metric_row(
                        &mut rbui,
                        "偏移校准",
                        format!("{:.0}% ({cal_ok}/{cal_denom})", cal_frac * 100.0),
                        cal_frac,
                        p.success,
                    );

                    metric_row(
                        &mut rbui,
                        "锚点命中",
                        if total_sampled > 0 {
                            format!(
                                "{:.0}% ({total_matched}/{total_sampled})",
                                anchor_hit_frac * 100.0
                            )
                        } else {
                            format!("{:.0}%", anchor_hit_frac * 100.0)
                        },
                        anchor_hit_frac,
                        p.primary,
                    );

                    metric_row(
                        &mut rbui,
                        "多级嵌套",
                        format!("{:.0}% ({nested_books_cnt}/{done_written})", nested_frac * 100.0),
                        nested_frac,
                        p.primary,
                    );

                    // 3-segment engine bar (规则/LLM/OCR)
                    rbui.horizontal(|ui| {
                        ui.label(t_body_sm("引擎 (规则/LLM/OCR)", p.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(t_mono_sm(
                                format!(
                                    "{:.0}% / {:.0}% / {:.0}%",
                                    rule_pct * 100.0,
                                    llm_pct * 100.0,
                                    ocr_pct * 100.0
                                ),
                                p.text,
                            ));
                        });
                    });
                    rbui.add_space(2.0);
                    segmented_progress_bar(
                        &mut rbui,
                        &[
                            (rule_pct, p.secondary),
                            (llm_pct, p.primary),
                            (ocr_pct, p.tertiary),
                        ],
                        p.surface_container,
                        5.0,
                    );

                    rbui.add_space(5.0);
                    hairline_h(&mut rbui, p.outline_variant);
                    rbui.add_space(5.0);

                    // 3-col summary grid (clamped cell width)
                    let (grid_rect, _) = rbui.allocate_exact_size(
                        Vec2::new(rbui.available_width().max(160.0), 36.0),
                        Sense::hover(),
                    );
                    let cell_w = (grid_rect.width() / 3.0).floor().max(54.0);
                    let summary_cells = [
                        ("单本耗时", format!("{avg_s:.2}s")),
                        ("Token", format_thousands(total_tokens)),
                        ("失败 / 重试", format!("{done_failed} / {}", app.batch_retry_count)),
                    ];
                    for (ci, (label, val)) in summary_cells.iter().enumerate() {
                        let cr = Rect::from_min_size(
                            Pos2::new(grid_rect.min.x + ci as f32 * cell_w, grid_rect.min.y),
                            Vec2::new((cell_w - 6.0).max(48.0), grid_rect.height()),
                        );
                        let mut cui = rbui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(cr)
                                .layout(Layout::top_down(Align::Min)),
                        );
                        cui.spacing_mut().item_spacing.y = 2.0;
                        cui.label(t_body_sm(*label, p.text_muted));
                        cui.label(RichText::new(val).font(font_mono(13.0)).color(p.text));
                    }

                    // Right footer band
                    let rf = Rect::from_min_max(
                        Pos2::new(right_rect.min.x, right_rect.max.y - ftr_h),
                        right_rect.max,
                    )
                    .shrink2(Vec2::new(14.0, 0.0));
                    let mut rfui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(rf)
                            .layout(Layout::left_to_right(Align::Center)),
                    );
                    rfui.spacing_mut().item_spacing.x = 6.0;
                    let all_ok = total > 0 && finished == total && done_failed == 0;
                    let foot_col = if all_ok { p.success } else { p.text_muted };
                    let (ir, _) = rfui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    draw_icon(rfui.painter(), ir.center(), 14.0, Icon::Verified, foot_col);
                    rfui.label(t_label_md(
                        if all_ok {
                            "全部完成"
                        } else if app.batch_running {
                            "处理中..."
                        } else if done_failed > 0 {
                            "有失败项"
                        } else {
                            "待启动"
                        },
                        foot_col,
                    ));
                    rfui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_enabled_ui(total > 0, |ui| {
                            if ink_button_sized(
                                ui,
                                Some(Icon::Download),
                                "导出报告",
                                BtnVariant::OutlineAccent,
                                24.0,
                                0.0,
                                p,
                            )
                            .on_hover_text("导出 JSON 报告")
                            .clicked()
                            {
                                let default_name = if app.batch_id.is_empty() {
                                    "inkmark_batch_report.json".to_owned()
                                } else {
                                    format!(
                                        "inkmark_batch_{}.json",
                                        app.batch_id.trim_start_matches('#')
                                    )
                                };
                                if let Some(dest) = rfd::FileDialog::new()
                                    .add_filter("JSON 报告", &["json"])
                                    .set_file_name(default_name)
                                    .save_file()
                                {
                                    match app.export_batch_report(&dest) {
                                        Ok(()) => {
                                            app.batch_notice = Some((
                                                format!("已导出至 {}", dest.display()),
                                                true,
                                            ));
                                        }
                                        Err(e) => {
                                            app.batch_notice = Some((e, false));
                                        }
                                    }
                                }
                            }
                        });
                    });
                }

                ui.add_space(10.0);
            });
        });
}

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

// ============================================================================
// Screen 6: Settings (1024px centered, outer ScrollArea, equal-height intrinsic cards)
// ============================================================================

pub fn render_settings(app: &mut InkMarkApp, ui: &mut Ui, ctx: &egui::Context, p: InkPalette) {
    let sync_id = egui::Id::new("inkmark_settings_card_max_h");
    let synced_h: f32 = ctx.data(|d| d.get_temp::<f32>(sync_id).unwrap_or(0.0));

    egui::ScrollArea::vertical()
        .id_salt("settings_outer_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            centered_container(ui, 1024.0, |ui| {
                // Header with bottom hairline (single 34px vertically centered row)
                let hdr_w = ui.available_width().max(160.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(hdr_w, 34.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        if ink_button_sized(
                            ui,
                            Some(Icon::ArrowLeft),
                            "返回",
                            BtnVariant::Outline,
                            34.0,
                            76.0,
                            p,
                        )
                        .clicked()
                        {
                            app.screen = app.prev_screen;
                        }
                        ui.label(t_headline_md("设置", p.text));

                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            if ink_button_sized(
                                ui,
                                Some(Icon::Check),
                                "保存",
                                BtnVariant::Primary,
                                34.0,
                                82.0,
                                p,
                            )
                            .clicked()
                            {
                                let prov = PROVIDERS
                                    .get(app.cfg_provider_idx)
                                    .unwrap_or(&PROVIDERS[0])
                                    .0;
                                let mode = if app.cfg_llm_enabled {
                                    SETTINGS_ACTIVE_LLM_MODES
                                        .get(app.cfg_default_mode_idx)
                                        .map(|(m, _)| *m)
                                        .unwrap_or("polish-scanned")
                                } else {
                                    "off"
                                };
                                match PdfTocService::save_full_llm_settings(
                                    prov,
                                    Some(&app.cfg_api_key),
                                    Some(&app.cfg_model),
                                    Some(&app.cfg_base_url),
                                    Some(mode),
                                ) {
                                    Ok(_) => {
                                        app.cfg_api_key.clear();
                                        app.config = PdfTocService::config_show();
                                        app.sync_settings_from_config();
                                        app.llm_choice = LlmChoice::Default;
                                        app.cfg_notice = None;
                                        app.show_toast("设置已保存", ctx);
                                        app.screen = app.prev_screen;
                                    }
                                    Err(e) => {
                                        app.cfg_notice = Some((format!("保存失败: {e}"), false));
                                    }
                                }
                            }

                            ui.add_enabled_ui(!app.cfg_testing, |ui| {
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::NetworkCheck),
                                    if app.cfg_testing { "测试中..." } else { "测试连接" },
                                    BtnVariant::OutlineAccent,
                                    34.0,
                                    96.0,
                                    p,
                                )
                                .clicked()
                                {
                                    app.trigger_test_connection(ctx);
                                }
                            });
                        });
                    },
                );

                ui.add_space(6.0);
                hairline_h(ui, p.outline_variant);
                ui.add_space(8.0);

                // Prominent top banner for connection test / save feedback (visible without scrolling!)
                if app.cfg_testing {
                    soft_card_frame(p, p.primary_container, p.secondary)
                        .inner_margin(Margin::symmetric(14, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width().max(160.0));
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                ui.spinner();
                                ui.label(t_label_md("正在测试连接...", p.on_primary_container));
                            });
                        });
                    ui.add_space(8.0);
                } else if let Some((msg, ok)) = &app.cfg_notice {
                    let (bg, border, fg, ic) = if *ok {
                        (
                            p.success_container,
                            p.success,
                            p.on_success_container,
                            Icon::CheckCircle,
                        )
                    } else {
                        (
                            p.error_container,
                            p.error,
                            p.on_error_container,
                            Icon::InfoCircle,
                        )
                    };
                    soft_card_frame(p, bg, border)
                        .inner_margin(Margin::symmetric(14, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width().max(160.0));
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                draw_icon(ui.painter(), ir.center(), 15.0, ic, fg);
                                ui.add(egui::Label::new(t_label_md(msg, fg)).wrap());
                            });
                        });
                    ui.add_space(8.0);
                }

                // 2 equal-height intrinsic cards (via 1-frame ctx.data max-height sync)
                let gap = 20.0;
                let col_w = ((ui.available_width() - gap) * 0.5).floor().max(160.0);
                let mut left_nat_h = 0.0_f32;
                let mut right_nat_h = 0.0_f32;

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;

                    // -------- Left Card: LLM 设置 --------
                    ui.allocate_ui_with_layout(
                        Vec2::new(col_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            card_frame(p).inner_margin(Margin::symmetric(20, 14)).show(ui, |ui| {
                                ui.set_width((col_w - 42.0).max(120.0));
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let y_start = ui.cursor().top();

                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let (ir, _) =
                                        ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                                    draw_icon(
                                        ui.painter(),
                                        ir.center(),
                                        18.0,
                                        Icon::Psychology,
                                        p.secondary,
                                    );
                                    ui.label(t_title_md("LLM 设置", p.text));
                                });
                                ui.add_space(6.0);

                                // 1. Master switch (single crisp row, zero redundant subtitle)
                                egui::Frame::new()
                                    .fill(p.surface_low)
                                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                                    .corner_radius(CornerRadius::same(8))
                                    .inner_margin(Margin::symmetric(14, 9))
                                    .show(ui, |ui| {
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(ui.available_width().max(120.0), 24.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.label(t_label_lg("启用 LLM", p.text));
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        toggle_switch(ui, &mut app.cfg_llm_enabled, p);
                                                    },
                                                );
                                            },
                                        );
                                    });

                                // 2. Default trigger strategy
                                ui.add_space(5.0);
                                ui.label(t_label_md("触发策略", p.text));
                                {
                                    let full_w = ui.available_width().max(120.0);
                                    ui.spacing_mut().interact_size.y = 34.0;
                                    ui.add_enabled_ui(app.cfg_llm_enabled, |ui| {
                                        let cur_lbl = if app.cfg_llm_enabled {
                                            SETTINGS_ACTIVE_LLM_MODES
                                                .get(app.cfg_default_mode_idx)
                                                .map(|(_, l)| *l)
                                                .unwrap_or("仅扫描版")
                                        } else {
                                            "已关闭"
                                        };
                                        egui::ComboBox::from_id_salt("set_mode_combo")
                                            .selected_text(t_body_md(
                                                cur_lbl,
                                                if app.cfg_llm_enabled {
                                                    p.text
                                                } else {
                                                    p.text_muted
                                                },
                                            ))
                                            .width(full_w)
                                            .show_ui(ui, |ui| {
                                                for (i, (_, label)) in
                                                    SETTINGS_ACTIVE_LLM_MODES.iter().enumerate()
                                                {
                                                    ui.selectable_value(
                                                        &mut app.cfg_default_mode_idx,
                                                        i,
                                                        *label,
                                                    );
                                                }
                                            });
                                    });
                                }

                                // 3. Provider
                                ui.add_space(5.0);
                                ui.label(t_label_md("提供商", p.text));
                                let prev_prov = app.cfg_provider_idx;
                                {
                                    let full_w = ui.available_width().max(120.0);
                                    ui.spacing_mut().interact_size.y = 34.0;
                                    let prov_label = PROVIDERS
                                        .get(app.cfg_provider_idx)
                                        .unwrap_or(&PROVIDERS[0])
                                        .1;
                                    egui::ComboBox::from_id_salt("set_prov_combo")
                                        .selected_text(t_body_md(prov_label, p.text))
                                        .width(full_w)
                                        .show_ui(ui, |ui| {
                                            for (i, (_, l)) in PROVIDERS.iter().enumerate() {
                                                ui.selectable_value(
                                                    &mut app.cfg_provider_idx,
                                                    i,
                                                    *l,
                                                );
                                            }
                                        });
                                }
                                let active_prov = PROVIDERS
                                    .get(app.cfg_provider_idx)
                                    .unwrap_or(&PROVIDERS[0])
                                    .0;
                                if app.cfg_provider_idx != prev_prov {
                                    app.load_provider_defaults_into_settings(active_prov);
                                }

                                // 4. Model name + quick-pick chips
                                ui.add_space(5.0);
                                ui.label(t_label_md("模型", p.text));
                                styled_text_edit(
                                    ui,
                                    &mut app.cfg_model,
                                    "输入模型名",
                                    f32::INFINITY,
                                    p,
                                );
                                ui.add_space(2.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
                                    for &preset in provider_model_presets(active_prov) {
                                        let active = app.cfg_model == preset;
                                        let var = if active {
                                            BtnVariant::NavActive
                                        } else {
                                            BtnVariant::OutlineSubtle
                                        };
                                        if ink_button_sized(ui, None, preset, var, 23.0, 0.0, p)
                                            .clicked()
                                        {
                                            app.cfg_model = preset.to_owned();
                                        }
                                    }
                                });

                                // 5. API Base URL
                                ui.add_space(5.0);
                                ui.label(t_label_md("API Base URL", p.text));
                                let url_hint = pdftools_core::config::provider_preset(active_prov)
                                    .map(|pr| pr.base_url)
                                    .unwrap_or("https://api.openai.com/v1/chat/completions");
                                styled_text_edit_ex(
                                    ui,
                                    &mut app.cfg_base_url,
                                    url_hint,
                                    f32::INFINITY,
                                    false,
                                    true,
                                    false,
                                    p,
                                );

                                // 6. API Key
                                ui.add_space(5.0);
                                let key_set = app
                                    .config
                                    .configured
                                    .get(active_prov)
                                    .copied()
                                    .unwrap_or(false);
                                ui.horizontal(|ui| {
                                    ui.label(t_label_md("API Key", p.text));
                                    if key_set {
                                        pill_badge(
                                            ui,
                                            "已配置",
                                            p.success_container,
                                            p.on_success_container,
                                        );
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let input_w = (ui.available_width() - 68.0).max(110.0);
                                    styled_text_edit_ex(
                                        ui,
                                        &mut app.cfg_api_key,
                                        if key_set {
                                            "已配置（留空不变）"
                                        } else {
                                            "输入 API Key"
                                        },
                                        input_w,
                                        !app.cfg_show_key,
                                        true,
                                        false,
                                        p,
                                    );
                                    if ink_button_sized(
                                        ui,
                                        None,
                                        if app.cfg_show_key { "隐藏" } else { "显示" },
                                        BtnVariant::OutlineSubtle,
                                        36.0,
                                        60.0,
                                        p,
                                    )
                                    .clicked()
                                    {
                                        app.cfg_show_key = !app.cfg_show_key;
                                    }
                                });

                                left_nat_h = ui.cursor().top() - y_start;
                                if synced_h > left_nat_h + 1.0 {
                                    ui.add_space(synced_h - left_nat_h);
                                }
                            });
                        },
                    );

                    // -------- Right Card: 解析参数 --------
                    ui.allocate_ui_with_layout(
                        Vec2::new(col_w, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            card_frame(p).inner_margin(Margin::symmetric(20, 14)).show(ui, |ui| {
                                ui.set_width((col_w - 42.0).max(120.0));
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let y_start = ui.cursor().top();

                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let (ir, _) =
                                        ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                                    draw_icon(
                                        ui.painter(),
                                        ir.center(),
                                        18.0,
                                        Icon::Tune,
                                        p.secondary,
                                    );
                                    ui.label(t_title_md("解析参数", p.text));
                                });
                                ui.add_space(8.0);

                                ui.label(t_label_md("目录页范围", p.text));
                                styled_text_edit_ex(
                                    ui,
                                    &mut app.toc_pages_input,
                                    "如 3-8（留空自动）",
                                    f32::INFINITY,
                                    false,
                                    true,
                                    false,
                                    p,
                                );

                                ui.add_space(8.0);
                                ui.label(t_label_md("页码偏移", p.text));
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    if ink_icon_button(
                                        ui,
                                        Icon::Minus,
                                        BtnVariant::Outline,
                                        Vec2::splat(36.0),
                                        14.0,
                                        p,
                                    )
                                    .clicked()
                                    {
                                        let cur = app
                                            .offset_input
                                            .trim()
                                            .trim_start_matches('+')
                                            .parse::<i32>()
                                            .unwrap_or(0);
                                        let next = cur - 1;
                                        app.offset_input = if next >= 0 {
                                            format!("+{next}")
                                        } else {
                                            next.to_string()
                                        };
                                    }
                                    let mid_w = (ui.available_width() - 44.0).max(80.0);
                                    styled_text_edit_ex(
                                        ui,
                                        &mut app.offset_input,
                                        "自动",
                                        mid_w,
                                        false,
                                        true,
                                        true,
                                        p,
                                    );
                                    if ink_icon_button(
                                        ui,
                                        Icon::Plus,
                                        BtnVariant::Outline,
                                        Vec2::splat(36.0),
                                        14.0,
                                        p,
                                    )
                                    .clicked()
                                    {
                                        let cur = app
                                            .offset_input
                                            .trim()
                                            .trim_start_matches('+')
                                            .parse::<i32>()
                                            .unwrap_or(0);
                                        let next = cur + 1;
                                        app.offset_input = if next >= 0 {
                                            format!("+{next}")
                                        } else {
                                            next.to_string()
                                        };
                                    }
                                });

                                ui.add_space(14.0);
                                checkbox_row(
                                    ui,
                                    "批量跳过已有书签",
                                    &mut app.batch_skip_existing,
                                    p,
                                );
                                ui.add_space(8.0);
                                checkbox_row(
                                    ui,
                                    "强制写入 (--force)",
                                    &mut app.force_write,
                                    p,
                                );
                                ui.add_space(8.0);
                                checkbox_row(
                                    ui,
                                    "不写入页码标签",
                                    &mut app.no_page_labels,
                                    p,
                                );

                                ui.add_space(14.0);
                                // Local OCR status card
                                egui::Frame::new()
                                    .fill(p.tile_tint)
                                    .stroke(Stroke::new(1.0_f32, p.outline_variant))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(14))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width().max(120.0));
                                        ui.horizontal(|ui| {
                                            ui.label(t_label_md("本地 OCR", p.text));
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    ui.spacing_mut().item_spacing.x = 6.0;
                                                    if ink_button_sized(
                                                        ui,
                                                        Some(Icon::Refresh),
                                                        "刷新",
                                                        BtnVariant::OutlineSubtle,
                                                        22.0,
                                                        0.0,
                                                        p,
                                                    )
                                                    .clicked()
                                                    {
                                                        app.refresh_config();
                                                        app.cfg_notice = Some((
                                                            if app.config.ocr.available {
                                                                format!(
                                                                    "OCR: {}",
                                                                    app.config
                                                                        .ocr
                                                                        .active_mode
                                                                        .as_deref()
                                                                        .unwrap_or("已就绪")
                                                                )
                                                            } else {
                                                                "未检测到 OCR".to_owned()
                                                            },
                                                            app.config.ocr.available,
                                                        ));
                                                    }
                                                    if app.config.ocr.available {
                                                        pill_badge(
                                                            ui,
                                                            "已就绪",
                                                            p.success_container,
                                                            p.on_success_container,
                                                        );
                                                    } else {
                                                        pill_badge(
                                                            ui,
                                                            "未安装",
                                                            p.surface_container,
                                                            p.text_muted,
                                                        );
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(6.0);
                                        let mode = app
                                            .config
                                            .ocr
                                            .active_mode
                                            .as_deref()
                                            .unwrap_or("未检测到 OCR");
                                        ui.label(t_body_sm(
                                            mode,
                                            if app.config.ocr.available {
                                                p.success
                                            } else {
                                                p.text_muted
                                            },
                                        ));
                                        if let Some(exe) = &app.config.ocr.exe_path {
                                            ui.add(
                                                egui::Label::new(t_body_sm(exe, p.text_muted))
                                                    .truncate(),
                                            );
                                        }
                                        ui.add_space(4.0);
                                        ui.add(
                                            egui::Label::new(t_body_sm(
                                                &app.config.config_path,
                                                p.text_muted,
                                            ))
                                            .truncate(),
                                        );
                                    });

                                right_nat_h = ui.cursor().top() - y_start;
                                if synced_h > right_nat_h + 1.0 {
                                    ui.add_space(synced_h - right_nat_h);
                                }
                            });
                        },
                    );
                });

                let max_nat_h = left_nat_h.max(right_nat_h);
                if (max_nat_h - synced_h).abs() > 1.0 {
                    ctx.data_mut(|d| d.insert_temp(sync_id, max_nat_h));
                    ctx.request_repaint();
                }

                ui.add_space(16.0);
            });
        });
}

// ============================================================================
// Screen 7: PDF Split by Bookmark Level (1024px centered)
// ============================================================================

pub fn render_split(app: &mut InkMarkApp, ui: &mut Ui, ctx: &egui::Context, p: InkPalette) {
    let total_avail_h = ui.available_height();
    egui::ScrollArea::vertical()
        .id_salt("split_outer_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            centered_container(ui, 1024.0, |ui| {
                let start_y = ui.cursor().top();

                // Stage header (single 36px vertically centered row, zero explanatory subtitle)
                let hdr_w = ui.available_width().max(160.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(hdr_w, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(t_headline_md("按章拆分", p.text));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;

                            let can_split = app.split_pdf_path.is_some()
                                && !app.split_outline.is_empty()
                                && !app.split_running;
                            ui.add_enabled_ui(can_split, |ui| {
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::Bolt),
                                    if app.split_running { "拆分中..." } else { "开始拆分" },
                                    BtnVariant::Primary,
                                    34.0,
                                    104.0,
                                    p,
                                )
                                .clicked()
                                {
                                    app.run_split(ctx);
                                }
                            });

                            if ink_button_sized(
                                ui,
                                Some(Icon::FolderOpen),
                                "选择 PDF",
                                BtnVariant::Outline,
                                34.0,
                                104.0,
                                p,
                            )
                            .clicked()
                            {
                                if let Some(path) = rfd::FileDialog::new()
                                    .add_filter("PDF 文件", &["pdf"])
                                    .pick_file()
                                {
                                    app.load_split_pdf(path, ctx);
                                }
                            }
                        });
                    },
                );

                ui.add_space(12.0);

                // Control Card: Source file chip + Level selector + Output directory
                card_frame(p)
                    .inner_margin(Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width().max(160.0));
                        let ctrl_row_w = ui.available_width().max(160.0);
                        ui.allocate_ui_with_layout(
                            Vec2::new(ctrl_row_w, 30.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                draw_icon(
                                    ui.painter(),
                                    ir.center(),
                                    16.0,
                                    Icon::PdfFile,
                                    p.secondary,
                                );
                                if let Some(path) = &app.split_pdf_path {
                                    let name = path
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("book.pdf");
                                    let badge_txt = if app.split_total_pages > 0 {
                                        Some(format!(
                                            "{}页 · {}书签",
                                            app.split_total_pages,
                                            app.split_outline.len()
                                        ))
                                    } else {
                                        None
                                    };
                                    let badge_w = badge_txt
                                        .as_ref()
                                        .map(|t| {
                                            ui.painter()
                                                .layout_no_wrap(
                                                    t.clone(),
                                                    font_bold(11.5),
                                                    p.on_primary_container,
                                                )
                                                .size()
                                                .x
                                                + 24.0
                                        })
                                        .unwrap_or(0.0);
                                    // Reserve 196px on right for 层级 + equal-width L1/L2/L3 pills
                                    let max_name_w =
                                        (ctrl_row_w - 196.0 - badge_w - 44.0).max(100.0);
                                    let nat_w = ui
                                        .painter()
                                        .layout_no_wrap(name.to_owned(), font_bold(14.0), p.text)
                                        .size()
                                        .x
                                        + 4.0;
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(nat_w.min(max_name_w), 22.0),
                                        Layout::left_to_right(Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(t_label_lg(name, p.text))
                                                    .truncate(),
                                            )
                                            .on_hover_text(name);
                                        },
                                    );
                                    if let Some(bt) = badge_txt {
                                        pill_badge(
                                            ui,
                                            &bt,
                                            p.primary_container,
                                            p.on_primary_container,
                                        );
                                    }
                                } else {
                                    ui.label(t_body_md("未选择 PDF", p.text_muted));
                                }

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    for (lvl, lbl) in [(3, "L3"), (2, "L2"), (1, "L1")] {
                                        let var = if app.split_level == lvl {
                                            BtnVariant::NavActive
                                        } else {
                                            BtnVariant::OutlineSubtle
                                        };
                                        if ink_button_sized(ui, None, lbl, var, 28.0, 44.0, p)
                                            .clicked()
                                        {
                                            app.split_level = lvl;
                                        }
                                    }
                                    ui.label(t_label_md("层级", p.text_muted));
                                });
                            },
                        );

                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.label(t_label_md("输出", p.text_muted));
                            let w = (ui.available_width() - 88.0).max(140.0);
                            styled_text_edit_ex(
                                ui,
                                &mut app.split_output_dir,
                                "默认同目录 <文件名>_chapters",
                                w,
                                false,
                                true,
                                false,
                                p,
                            );
                            if ink_button_sized(
                                ui,
                                Some(Icon::FolderOpen),
                                "浏览",
                                BtnVariant::Outline,
                                36.0,
                                76.0,
                                p,
                            )
                            .clicked()
                            {
                                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                    app.split_output_dir = dir.display().to_string();
                                }
                            }
                        });
                    });

                if let Some(err) = &app.split_error {
                    ui.add_space(8.0);
                    soft_card_frame(p, p.error_container, p.error)
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.label(t_body_sm(err, p.on_error_container));
                        });
                }

                if let Some(rep) = &app.split_report {
                    ui.add_space(8.0);
                    soft_card_frame(p, p.success_container, p.success)
                        .inner_margin(Margin::symmetric(14, 7))
                        .show(ui, |ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(ui.available_width().max(160.0), 26.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let (ir, _) =
                                        ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                    draw_icon(
                                        ui.painter(),
                                        ir.center(),
                                        15.0,
                                        Icon::CheckCircle,
                                        p.on_success_container,
                                    );
                                    ui.label(t_label_md(
                                        format!("已拆分 {} 章 (L{})", rep.chapters_created, rep.level),
                                        p.on_success_container,
                                    ));
                                    let out_dir_clone = rep.output_dir.clone();
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        if ink_button_sized(
                                            ui,
                                            Some(Icon::FolderOpen),
                                            "打开目录",
                                            BtnVariant::OutlineAccent,
                                            26.0,
                                            0.0,
                                            p,
                                        )
                                        .clicked()
                                        {
                                            InkMarkApp::open_folder_in_os(&out_dir_clone);
                                        }
                                    });
                                },
                            );
                        });
                }

                ui.add_space(12.0);

                // Compute preview chapter rows at selected level
                let total_p = app.split_total_pages;
                let lvl = app.split_level.max(1);
                let mut preview_chapters: Vec<(usize, String, usize, usize, usize)> = Vec::new();
                for (idx, node) in app.split_outline.iter().enumerate() {
                    if node.level == lvl && node.pdf_page >= 1 && (node.pdf_page as usize) <= total_p
                    {
                        let sp = node.pdf_page as usize;
                        let ep = (node.pdf_end.max(node.pdf_page) as usize).min(total_p);
                        let mut sub_cnt = 0usize;
                        for (j, cand) in app.split_outline.iter().enumerate().skip(idx) {
                            if j > idx && cand.level <= lvl {
                                break;
                            }
                            let cp = cand.pdf_page as usize;
                            if cp >= sp && cp <= ep {
                                sub_cnt += 1;
                            }
                        }
                        preview_chapters.push((preview_chapters.len() + 1, node.title.clone(), sp, ep, sub_cnt));
                    }
                }

                // Banded chapter preview table
                let used_h = ui.cursor().top() - start_y;
                let table_h = (total_avail_h - used_h - 12.0).max(280.0);
                let (card_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width().max(160.0), table_h),
                    Sense::hover(),
                );
                let hdr_h = 40.0;
                paint_banded_card_chrome(
                    ui.painter(),
                    card_rect,
                    hdr_h,
                    0.0,
                    p.surface_low,
                    None,
                    p,
                );

                // Header band
                let hr = Rect::from_min_max(
                    card_rect.min,
                    Pos2::new(card_rect.max.x, card_rect.min.y + hdr_h),
                )
                .shrink2(Vec2::new(16.0, 0.0));
                let mut hui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(hr)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                hui.spacing_mut().item_spacing.x = 7.0;
                let (ir, _) = hui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                draw_icon(hui.painter(), ir.center(), 15.0, Icon::ListAlt, p.secondary);
                hui.label(t_label_lg(format!("章节预览 (L{lvl})"), p.text));
                hui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(t_body_sm(
                        format!("{} 章", preview_chapters.len()),
                        p.text_muted,
                    ));
                });

                // Body
                let br = Rect::from_min_max(
                    Pos2::new(card_rect.min.x + 1.0, card_rect.min.y + hdr_h + 1.0),
                    Pos2::new(card_rect.max.x - 1.0, card_rect.max.y - 1.0),
                )
                .shrink2(Vec2::new(14.0, 6.0));
                let mut bui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(br)
                        .layout(Layout::top_down(Align::Min)),
                );
                egui::ScrollArea::vertical()
                    .id_salt("split_chapters_scroll")
                    .auto_shrink([false, false])
                    .show(&mut bui, |ui| {
                        if app.split_running {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(6.0);
                                ui.label(t_body_sm("拆分中...", p.text_muted));
                            });
                            return;
                        }
                        if preview_chapters.is_empty() {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                ui.label(t_body_sm(
                                    if app.split_pdf_path.is_none() {
                                        "请先选择 PDF"
                                    } else {
                                        "该层级无书签"
                                    },
                                    p.text_muted,
                                ));
                            });
                            return;
                        }
                        for (idx, (seq, title, sp, ep, sub_cnt)) in
                            preview_chapters.iter().enumerate()
                        {
                            if idx > 0 {
                                hairline_h(
                                    ui,
                                    Color32::from_rgba_unmultiplied(
                                        p.outline_variant.r(),
                                        p.outline_variant.g(),
                                        p.outline_variant.b(),
                                        130,
                                    ),
                                );
                            }
                            let (rr, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width().max(120.0), 38.0),
                                Sense::hover(),
                            );
                            let mut rui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(rr.shrink2(Vec2::new(4.0, 0.0)))
                                    .layout(Layout::left_to_right(Align::Center)),
                            );
                            rui.spacing_mut().item_spacing.x = 10.0;
                            tag_badge_sm(
                                &mut rui,
                                &format!("{seq:02}"),
                                p.primary_container,
                                p.secondary,
                            );
                            let title_w = (rui.available_width() - 252.0).max(120.0);
                            rui.allocate_ui_with_layout(
                                Vec2::new(title_w, 22.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(title)
                                                .font(font_bold(13.0))
                                                .color(p.text),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                            rui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 10.0;
                                pill_badge(
                                    ui,
                                    &format!("{sub_cnt} 书签"),
                                    p.surface_container,
                                    p.text_muted,
                                );
                                ui.allocate_ui_with_layout(
                                    Vec2::new(54.0, 20.0),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        ui.label(t_body_sm(
                                            format!("{}页", ep.saturating_sub(*sp) + 1),
                                            p.text,
                                        ));
                                    },
                                );
                                ui.allocate_ui_with_layout(
                                    Vec2::new(96.0, 20.0),
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        ui.label(t_mono_sm(format!("P.{sp}-P.{ep}"), p.secondary));
                                    },
                                );
                            });
                        }
                    });
            });
        });
}

// ============================================================================
// Screen 8: Bookmark Health Audit (1024px centered)
// ============================================================================

fn issue_label_and_color(issue: &str, p: InkPalette) -> (String, Color32, Color32) {
    if issue == "missing_outline" {
        ("缺目录".to_owned(), p.error_container, p.on_error_container)
    } else if issue == "missing_page_labels" {
        (
            "缺页码标签".to_owned(),
            p.tertiary_container,
            p.on_tertiary_container,
        )
    } else if issue == "flat_hierarchy_only_level_1" {
        (
            "单级扁平".to_owned(),
            p.tertiary_container,
            p.on_tertiary_container,
        )
    } else if let Some(n) = issue.strip_prefix("invalid_page_targets:") {
        (
            format!("越界页码 {n}"),
            p.error_container,
            p.on_error_container,
        )
    } else if let Some(n) = issue.strip_prefix("non_monotonic_entries:") {
        (
            format!("非单调 {n}"),
            p.tertiary_container,
            p.on_tertiary_container,
        )
    } else if issue.starts_with("open_error:") {
        ("读取失败".to_owned(), p.error_container, p.on_error_container)
    } else {
        (issue.to_owned(), p.surface_container, p.text_muted)
    }
}

pub fn render_audit(app: &mut InkMarkApp, ui: &mut Ui, ctx: &egui::Context, p: InkPalette) {
    let total_avail_h = ui.available_height();
    let total = app.audit_results.len();
    let healthy = app.audit_results.iter().filter(|r| r.healthy).count();
    let unhealthy = total.saturating_sub(healthy);
    let missing_cnt = app
        .audit_results
        .iter()
        .filter(|r| r.issues.iter().any(|s| s == "missing_outline"))
        .count();

    egui::ScrollArea::vertical()
        .id_salt("audit_outer_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            centered_container(ui, 1024.0, |ui| {
                let start_y = ui.cursor().top();

                // Stage header (single 36px vertically centered row; width-capped target path)
                let hdr_w = ui.available_width().max(160.0);
                let right_reserve = if missing_cnt > 0 { 330.0 } else { 200.0 };
                ui.allocate_ui_with_layout(
                    Vec2::new(hdr_w, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(t_headline_md("目录体检", p.text));
                        if !app.audit_target.is_empty() {
                            let path_w = (hdr_w - right_reserve - 110.0).max(80.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(path_w, 22.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(t_body_sm(&app.audit_target, p.text_muted))
                                            .truncate(),
                                    )
                                    .on_hover_text(&app.audit_target);
                                },
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if missing_cnt > 0
                                && ink_button_sized(
                                    ui,
                                    Some(Icon::Bolt),
                                    &format!("加入批量 ({missing_cnt})"),
                                    BtnVariant::Primary,
                                    34.0,
                                    0.0,
                                    p,
                                )
                                .clicked()
                            {
                                app.add_missing_toc_audit_to_batch();
                                app.screen = ActiveScreen::Batch;
                            }
                            ui.add_enabled_ui(!app.audit_running, |ui| {
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::FolderOpen),
                                    "扫文件夹",
                                    BtnVariant::Outline,
                                    34.0,
                                    96.0,
                                    p,
                                )
                                .clicked()
                                {
                                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                        app.run_audit(dir.display().to_string(), ctx);
                                    }
                                }
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::PdfFile),
                                    "扫 PDF",
                                    BtnVariant::OutlineAccent,
                                    34.0,
                                    86.0,
                                    p,
                                )
                                .clicked()
                                {
                                    if let Some(file) = rfd::FileDialog::new()
                                        .add_filter("PDF 文件", &["pdf"])
                                        .pick_file()
                                    {
                                        app.run_audit(file.display().to_string(), ctx);
                                    }
                                }
                            });
                        });
                    },
                );

                ui.add_space(12.0);

                // 3 Sleek 68px Flush-Edge KPI Cards (zero explanatory fluff)
                let gap = 14.0;
                let strip_w = ui.available_width().max(240.0);
                let base_kpi_w = ((strip_w - gap * 2.0) / 3.0).floor().max(110.0);
                let kpi_h = 68.0;
                let (strip, _) = ui.allocate_exact_size(
                    Vec2::new(strip_w, kpi_h),
                    Sense::hover(),
                );
                let cards = [
                    ("总数", format!("{total}"), Icon::ListAlt, p.secondary),
                    ("健康", format!("{healthy}"), Icon::ShieldCheck, p.success),
                    (
                        "待处理",
                        format!("{unhealthy}"),
                        Icon::InfoCircle,
                        if unhealthy > 0 { p.tertiary } else { p.text_muted },
                    ),
                ];
                for (i, (title, val, ic, col)) in cards.iter().enumerate() {
                    let x = strip.min.x + i as f32 * (base_kpi_w + gap);
                    let w = if i == 2 {
                        (strip.max.x - x).max(110.0)
                    } else {
                        base_kpi_w
                    };
                    let r = Rect::from_min_size(Pos2::new(x, strip.min.y), Vec2::new(w, kpi_h));
                    ui.painter().rect(
                        r,
                        CornerRadius::same(12),
                        p.card,
                        Stroke::new(1.0_f32, p.outline_variant),
                        StrokeKind::Inside,
                    );
                    let mut kui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(r.shrink2(Vec2::new(16.0, 10.0)))
                            .layout(Layout::top_down(Align::Min)),
                    );
                    kui.spacing_mut().item_spacing.y = 3.0;
                    kui.horizontal(|ui| {
                        ui.label(t_label_md(*title, p.text_muted));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                            draw_icon(ui.painter(), ir.center(), 16.0, *ic, *col);
                        });
                    });
                    kui.label(t_headline_md(val, p.text));
                }

                if let Some(err) = &app.audit_error {
                    ui.add_space(8.0);
                    soft_card_frame(p, p.error_container, p.error)
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.label(t_body_sm(err, p.on_error_container));
                        });
                } else if let Some(msg) = &app.audit_notice {
                    ui.add_space(8.0);
                    soft_card_frame(p, p.success_container, p.success)
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.label(t_body_sm(msg, p.on_success_container));
                        });
                }

                ui.add_space(12.0);

                // Banded Audit Results Table
                let used_h = ui.cursor().top() - start_y;
                let table_h = (total_avail_h - used_h - 12.0).max(300.0);
                let (card_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width().max(160.0), table_h),
                    Sense::hover(),
                );
                let hdr_h = 40.0;
                paint_banded_card_chrome(
                    ui.painter(),
                    card_rect,
                    hdr_h,
                    0.0,
                    p.surface_low,
                    None,
                    p,
                );

                let hr = Rect::from_min_max(
                    card_rect.min,
                    Pos2::new(card_rect.max.x, card_rect.min.y + hdr_h),
                )
                .shrink2(Vec2::new(16.0, 0.0));
                let mut hui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(hr)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                hui.spacing_mut().item_spacing.x = 7.0;
                let (ir, _) = hui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                draw_icon(hui.painter(), ir.center(), 15.0, Icon::ShieldCheck, p.secondary);
                hui.label(t_label_lg("检查结果", p.text));
                hui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(t_mono_sm(format!("{healthy}/{total}"), p.text_muted));
                });

                let br = Rect::from_min_max(
                    Pos2::new(card_rect.min.x + 1.0, card_rect.min.y + hdr_h + 1.0),
                    Pos2::new(card_rect.max.x - 1.0, card_rect.max.y - 1.0),
                )
                .shrink2(Vec2::new(14.0, 6.0));
                let mut bui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(br)
                        .layout(Layout::top_down(Align::Min)),
                );

                let mut open_pdf: Option<PathBuf> = None;
                egui::ScrollArea::vertical()
                    .id_salt("audit_results_scroll")
                    .auto_shrink([false, false])
                    .show(&mut bui, |ui| {
                        if app.audit_running {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(6.0);
                                ui.label(t_body_sm("扫描中...", p.text_muted));
                            });
                            return;
                        }
                        if app.audit_results.is_empty() {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                ui.label(t_body_sm("请选择 PDF 或文件夹", p.text_muted));
                            });
                            return;
                        }
                        for (idx, item) in app.audit_results.iter().enumerate() {
                            if idx > 0 {
                                hairline_h(
                                    ui,
                                    Color32::from_rgba_unmultiplied(
                                        p.outline_variant.r(),
                                        p.outline_variant.g(),
                                        p.outline_variant.b(),
                                        130,
                                    ),
                                );
                            }
                            let (rr, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width().max(120.0), 48.0),
                                Sense::hover(),
                            );
                            let mut rui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(rr.shrink2(Vec2::new(4.0, 4.0)))
                                    .layout(Layout::left_to_right(Align::Center)),
                            );
                            rui.spacing_mut().item_spacing.x = 10.0;

                            let fname = Path::new(&item.pdf_path)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or(&item.pdf_path);
                            let left_w = (rui.available_width() - 320.0).max(140.0);
                            rui.allocate_ui_with_layout(
                                Vec2::new(left_w, 36.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(fname)
                                                .font(font_bold(13.0))
                                                .color(p.text),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(fname);
                                    let kind_txt = if item.is_scanned { "扫描版" } else { "文字版" };
                                    ui.add(
                                        egui::Label::new(t_body_sm(
                                            format!(
                                                "{}页 · {kind_txt} · {}书签 · {}标签",
                                                item.total_pages,
                                                item.bookmark_count,
                                                item.page_label_count
                                            ),
                                            p.text_muted,
                                        ))
                                        .truncate(),
                                    );
                                },
                            );

                            rui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::Compare),
                                    "校对",
                                    BtnVariant::OutlineAccent,
                                    26.0,
                                    0.0,
                                    p,
                                )
                                .clicked()
                                {
                                    open_pdf = Some(PathBuf::from(&item.pdf_path));
                                }

                                if item.healthy {
                                    pill_badge_icon(
                                        ui,
                                        Icon::CheckCircle,
                                        "健康",
                                        p.success_container,
                                        p.on_success_container,
                                    );
                                } else {
                                    for iss in item.issues.iter().take(3) {
                                        let (lbl, bg, fg) = issue_label_and_color(iss, p);
                                        let resp = ui
                                            .scope(|ui| {
                                                pill_badge(ui, &lbl, bg, fg);
                                            })
                                            .response;
                                        if let Some(detail) = iss.strip_prefix("open_error:") {
                                            resp.on_hover_text(detail.trim());
                                        }
                                    }
                                }
                            });
                        }
                    });
                if let Some(path) = open_pdf {
                    if path.exists() {
                        app.load_single_pdf(path, ctx, true);
                    } else {
                        app.screen = ActiveScreen::Compare;
                    }
                }
            });
        });
}

// ============================================================================
// Screen 9: Zotero Direct Library Browser (1024px centered)
// ============================================================================

pub fn render_zotero(app: &mut InkMarkApp, ui: &mut Ui, ctx: &egui::Context, p: InkPalette) {
    let total_avail_h = ui.available_height();
    egui::ScrollArea::vertical()
        .id_salt("zotero_outer_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            centered_container(ui, 1024.0, |ui| {
                let start_y = ui.cursor().top();

                // Stage header (single 36px vertically centered row; width-capped detected path)
                let hdr_w = ui.available_width().max(160.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(hdr_w, 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(t_headline_md("Zotero 书库", p.text));
                        if !app.zotero_detected_dir.is_empty() {
                            let path_w = (hdr_w - 320.0).max(80.0);
                            ui.allocate_ui_with_layout(
                                Vec2::new(path_w, 22.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(t_body_sm(
                                            &app.zotero_detected_dir,
                                            p.text_muted,
                                        ))
                                        .truncate(),
                                    )
                                    .on_hover_text(&app.zotero_detected_dir);
                                },
                            );
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            ui.add_enabled_ui(!app.zotero_loading, |ui| {
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::Refresh),
                                    if app.zotero_loading { "扫描中..." } else { "刷新" },
                                    BtnVariant::Primary,
                                    34.0,
                                    82.0,
                                    p,
                                )
                                .clicked()
                                {
                                    app.trigger_zotero_scan(ctx);
                                }
                            });
                            if ink_button_sized(
                                ui,
                                Some(Icon::FolderOpen),
                                "更改目录",
                                BtnVariant::Outline,
                                34.0,
                                96.0,
                                p,
                            )
                            .clicked()
                            {
                                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                    app.zotero_dir_input = dir.display().to_string();
                                    app.trigger_zotero_scan(ctx);
                                }
                            }
                        });
                    },
                );

                ui.add_space(12.0);

                // Filter & Search bar (exact height & zero trailing gap)
                card_frame(p)
                    .inner_margin(Margin::symmetric(14, 10))
                    .show(ui, |ui| {
                        let bar_w = ui.available_width().max(160.0);
                        ui.set_width(bar_w);
                        ui.allocate_ui_with_layout(
                            Vec2::new(bar_w, 36.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                let (ir, _) =
                                    ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                                draw_icon(
                                    ui.painter(),
                                    ir.center(),
                                    15.0,
                                    Icon::Search,
                                    p.secondary,
                                );
                                // Exact right controls: 仅缺目录(80) + 读目录(68) + 筛选(72) + gaps(4*8) + icon(16) = 268px
                                let search_w = (bar_w - 268.0).max(120.0);
                                let resp = styled_text_edit(
                                    ui,
                                    &mut app.zotero_query,
                                    "搜索 Key 或书名...",
                                    search_w,
                                    p,
                                );
                                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    app.trigger_zotero_scan(ctx);
                                }

                                let miss_var = if app.zotero_missing_only {
                                    BtnVariant::NavActive
                                } else {
                                    BtnVariant::OutlineSubtle
                                };
                                if ink_button_sized(ui, None, "仅缺目录", miss_var, 36.0, 80.0, p)
                                    .clicked()
                                {
                                    app.zotero_missing_only = !app.zotero_missing_only;
                                    if !app.is_demo_mode() {
                                        app.trigger_zotero_scan(ctx);
                                    }
                                }

                                let insp_var = if app.zotero_inspect_pdfs {
                                    BtnVariant::NavActive
                                } else {
                                    BtnVariant::OutlineSubtle
                                };
                                if ink_button_sized(ui, None, "读目录", insp_var, 36.0, 68.0, p)
                                    .clicked()
                                {
                                    app.zotero_inspect_pdfs = !app.zotero_inspect_pdfs;
                                    if !app.is_demo_mode() {
                                        app.trigger_zotero_scan(ctx);
                                    }
                                }

                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if ink_button_sized(
                                        ui,
                                        Some(Icon::Search),
                                        "筛选",
                                        BtnVariant::SecondaryTonal,
                                        36.0,
                                        72.0,
                                        p,
                                    )
                                    .clicked()
                                    {
                                        app.trigger_zotero_scan(ctx);
                                    }
                                });
                            },
                        );
                    });

                if let Some(err) = &app.zotero_error {
                    ui.add_space(8.0);
                    soft_card_frame(p, p.error_container, p.error)
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.label(t_body_sm(err, p.on_error_container));
                        });
                } else if let Some(msg) = &app.zotero_notice {
                    ui.add_space(8.0);
                    soft_card_frame(p, p.success_container, p.success)
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.label(t_body_sm(msg, p.on_success_container));
                        });
                }

                ui.add_space(12.0);

                // Banded Zotero PDF list
                let q_low = app.zotero_query.trim().to_lowercase();
                let visible_items: Vec<&pdftools_core::models::ZoteroPdfItem> = app
                    .zotero_items
                    .iter()
                    .filter(|it| {
                        if app.zotero_missing_only && it.needs_toc == Some(false) {
                            return false;
                        }
                        if !q_low.is_empty() {
                            let hay = format!("{} {}", it.key, it.title).to_lowercase();
                            if !hay.contains(&q_low) {
                                return false;
                            }
                        }
                        true
                    })
                    .collect();

                let used_h = ui.cursor().top() - start_y;
                let table_h = (total_avail_h - used_h - 12.0).max(320.0);
                let (card_rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width().max(160.0), table_h),
                    Sense::hover(),
                );
                let hdr_h = 40.0;
                paint_banded_card_chrome(
                    ui.painter(),
                    card_rect,
                    hdr_h,
                    0.0,
                    p.surface_low,
                    None,
                    p,
                );

                let hr = Rect::from_min_max(
                    card_rect.min,
                    Pos2::new(card_rect.max.x, card_rect.min.y + hdr_h),
                )
                .shrink2(Vec2::new(16.0, 0.0));
                let mut hui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(hr)
                        .layout(Layout::left_to_right(Align::Center)),
                );
                hui.spacing_mut().item_spacing.x = 7.0;
                let (ir, _) = hui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                draw_icon(hui.painter(), ir.center(), 15.0, Icon::Library, p.secondary);
                hui.label(t_label_lg("PDF 列表", p.text));
                let is_capped =
                    app.zotero_truncated || app.zotero_items.len() >= crate::ZOTERO_SCAN_LIMIT;
                hui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(t_body_sm(
                        format!("{} 本", visible_items.len()),
                        p.text_muted,
                    ));
                    if is_capped {
                        tag_badge_sm(
                            ui,
                            "前 80 条，可搜索筛选",
                            p.tertiary_container,
                            p.on_tertiary_container,
                        );
                    }
                });

                let br = Rect::from_min_max(
                    Pos2::new(card_rect.min.x + 1.0, card_rect.min.y + hdr_h + 1.0),
                    Pos2::new(card_rect.max.x - 1.0, card_rect.max.y - 1.0),
                )
                .shrink2(Vec2::new(14.0, 6.0));
                let mut bui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(br)
                        .layout(Layout::top_down(Align::Min)),
                );

                let mut open_compare: Option<PathBuf> = None;
                let mut add_to_batch: Option<(String, PathBuf)> = None;

                egui::ScrollArea::vertical()
                    .id_salt("zotero_items_scroll")
                    .auto_shrink([false, false])
                    .show(&mut bui, |ui| {
                        if app.zotero_loading {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                ui.spinner();
                                ui.add_space(6.0);
                                ui.label(t_body_sm("扫描中...", p.text_muted));
                            });
                            return;
                        }
                        if visible_items.is_empty() {
                            ui.add_space(60.0);
                            ui.vertical_centered(|ui| {
                                ui.label(t_body_sm("无匹配 PDF", p.text_muted));
                            });
                            return;
                        }
                        for (idx, item) in visible_items.iter().enumerate() {
                            if idx > 0 {
                                hairline_h(
                                    ui,
                                    Color32::from_rgba_unmultiplied(
                                        p.outline_variant.r(),
                                        p.outline_variant.g(),
                                        p.outline_variant.b(),
                                        130,
                                    ),
                                );
                            }
                            let (rr, _) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width().max(120.0), 48.0),
                                Sense::hover(),
                            );
                            let mut rui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(rr.shrink2(Vec2::new(4.0, 4.0)))
                                    .layout(Layout::left_to_right(Align::Center)),
                            );
                            rui.spacing_mut().item_spacing.x = 10.0;

                            // Uniform 112px column for zotero:KEY so all titles align cleanly
                            rui.allocate_ui_with_layout(
                                Vec2::new(112.0, 22.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    tag_badge_sm(
                                        ui,
                                        &format!("zotero:{}", item.key),
                                        p.badge_module_bg,
                                        p.secondary,
                                    );
                                },
                            );

                            let left_w = (rui.available_width() - 248.0).max(120.0);
                            rui.allocate_ui_with_layout(
                                Vec2::new(left_w, 36.0),
                                Layout::top_down(Align::Min),
                                |ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&item.title)
                                                .font(font_bold(13.0))
                                                .color(p.text),
                                        )
                                        .truncate(),
                                    )
                                    .on_hover_text(&item.title);
                                    let sub = match (item.total_pages, item.bookmark_count) {
                                        (Some(tp), Some(bm)) => format!("{tp}页 · {bm}书签"),
                                        _ => item.pdf_path.clone(),
                                    };
                                    ui.add(
                                        egui::Label::new(t_body_sm(&sub, p.text_muted)).truncate(),
                                    )
                                    .on_hover_text(&item.pdf_path);
                                },
                            );

                            rui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::Plus),
                                    "入批量",
                                    BtnVariant::Outline,
                                    26.0,
                                    0.0,
                                    p,
                                )
                                .clicked()
                                {
                                    add_to_batch =
                                        Some((item.title.clone(), PathBuf::from(&item.pdf_path)));
                                }
                                if ink_button_sized(
                                    ui,
                                    Some(Icon::Compare),
                                    "校对",
                                    BtnVariant::Primary,
                                    26.0,
                                    0.0,
                                    p,
                                )
                                .clicked()
                                {
                                    open_compare = Some(PathBuf::from(&item.pdf_path));
                                }
                                if let Some(needs) = item.needs_toc {
                                    if needs {
                                        let lbl = if item.bookmark_count.unwrap_or(0) > 0 {
                                            "需补全"
                                        } else {
                                            "缺目录"
                                        };
                                        pill_badge(
                                            ui,
                                            lbl,
                                            p.tertiary_container,
                                            p.on_tertiary_container,
                                        );
                                    } else {
                                        pill_badge(
                                            ui,
                                            "已有",
                                            p.success_container,
                                            p.on_success_container,
                                        );
                                    }
                                }
                            });
                        }
                        if is_capped {
                            ui.add_space(8.0);
                            ui.vertical_centered(|ui| {
                                ui.label(t_body_sm("前 80 条，可搜索筛选", p.text_muted));
                            });
                            ui.add_space(4.0);
                        }
                    });

                if let Some(path) = open_compare {
                    if path.exists() {
                        app.load_single_pdf(path, ctx, true);
                    } else {
                        app.screen = ActiveScreen::Compare;
                    }
                }
                if let Some((title, path)) = add_to_batch {
                    let added = app.add_batch_files(vec![path]);
                    app.zotero_notice = Some(if added > 0 {
                        format!("已加入批量: {title}")
                    } else {
                        format!("已在队列: {title}")
                    });
                }
            });
        });
}
