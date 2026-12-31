package com.inkmark.pdf.ui.screens

import android.graphics.Bitmap
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.FormatListBulleted
import androidx.compose.material.icons.automirrored.rounded.MenuBook
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.ArrowDownward
import androidx.compose.material.icons.rounded.ArrowUpward
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.DeleteOutline
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Edit
import androidx.compose.material.icons.rounded.FileDownload
import androidx.compose.material.icons.rounded.Save
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material.icons.rounded.ViewAgenda
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.inkmark.pdf.model.CompareViewMode
import com.inkmark.pdf.model.DocumentSession
import com.inkmark.pdf.model.OutlineLogic
import com.inkmark.pdf.model.TocItem
import com.inkmark.pdf.ui.components.InkCard
import com.inkmark.pdf.ui.components.InkDottedLeader
import com.inkmark.pdf.ui.components.InkOutlinePillButton
import com.inkmark.pdf.ui.components.InkPillBadge
import com.inkmark.pdf.ui.components.InkPrimaryPillButton
import com.inkmark.pdf.ui.components.InkSegmentedBar
import com.inkmark.pdf.ui.components.InkSelectableChip
import com.inkmark.pdf.ui.components.InkSpinningArc
import com.inkmark.pdf.ui.components.InkTopBarShell
import com.inkmark.pdf.ui.components.PillTone
import com.inkmark.pdf.ui.theme.InkMarkMonoStyles
import com.inkmark.pdf.ui.theme.InkMarkTheme

@Composable
fun CompareScreen(
    session: DocumentSession?,
    previewBitmap: Bitmap?,
    isRenderingPage: Boolean,
    viewMode: CompareViewMode,
    isEditMode: Boolean,
    showSearchBar: Boolean,
    searchQuery: String,
    onBack: () -> Unit,
    onOpenSettings: () -> Unit,
    onPickSinglePdf: () -> Unit,
    onSetViewMode: (CompareViewMode) -> Unit,
    onToggleSearch: () -> Unit,
    onSearchQueryChange: (String) -> Unit,
    onToggleEdit: () -> Unit,
    onReRecognize: () -> Unit,
    onAdjustOffset: (Int) -> Unit,
    onJumpFirstAnomaly: () -> Unit,
    onStepPage: (Int) -> Unit,
    onJumpToPage: (Int) -> Unit,
    onAddNode: (String, Int, Int) -> Unit,
    onUpdateNode: (Long, String, Int, Int) -> Unit,
    onCycleLevel: (Long) -> Unit,
    onDeleteNode: (Long) -> Unit,
    onMoveNode: (Long, Int) -> Unit,
    onSave: () -> Unit,
    onSaveAs: () -> Unit
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme

    var editingNode by remember { mutableStateOf<TocItem?>(null) }
    var showAddDialog by remember { mutableStateOf(false) }

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(scheme.background)
    ) {
        InkTopBarShell(
            leading = {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    IconButton(onClick = onBack, modifier = Modifier.size(34.dp)) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                            contentDescription = "返回",
                            tint = scheme.onSurface
                        )
                    }
                    Text(
                        text = session?.displayName ?: "目录",
                        fontSize = 15.sp,
                        fontWeight = FontWeight.Bold,
                        color = scheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            },
            trailing = {
                if (session != null) {
                    IconButton(onClick = onToggleSearch, modifier = Modifier.size(36.dp)) {
                        Icon(
                            imageVector = Icons.Rounded.Search,
                            contentDescription = "搜索",
                            tint = if (showSearchBar) scheme.secondary else scheme.onSurfaceVariant,
                            modifier = Modifier.size(19.dp)
                        )
                    }
                }
                IconButton(onClick = onOpenSettings, modifier = Modifier.size(36.dp)) {
                    Icon(
                        imageVector = Icons.Rounded.Settings,
                        contentDescription = "设置",
                        tint = scheme.onSurfaceVariant,
                        modifier = Modifier.size(19.dp)
                    )
                }
            }
        )

        if (session == null) {
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .padding(24.dp),
                contentAlignment = Alignment.Center
            ) {
                Column(
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(14.dp)
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Description,
                        contentDescription = null,
                        tint = scheme.onSurfaceVariant,
                        modifier = Modifier.size(40.dp)
                    )
                    InkPrimaryPillButton(
                        text = "选择 PDF",
                        icon = Icons.Rounded.Description,
                        onClick = onPickSinglePdf
                    )
                }
            }
            return
        }

        val visibleNodes = remember(session.nodes, searchQuery) {
            val q = searchQuery.trim()
            if (q.isEmpty()) session.nodes
            else session.nodes.filter {
                it.title.contains(q, ignoreCase = true) || it.pdfPage.toString().contains(q)
            }
        }

        Column(
            modifier = Modifier
                .weight(1f)
                .padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            // View mode switcher: 对比 / 目录 / 原页
            InkSegmentedBar(
                options = listOf(
                    CompareViewMode.SPLIT.label to Icons.Rounded.ViewAgenda,
                    CompareViewMode.OUTLINE.label to Icons.AutoMirrored.Rounded.FormatListBulleted,
                    CompareViewMode.PAGE.label to Icons.AutoMirrored.Rounded.MenuBook
                ),
                selectedIndex = CompareViewMode.entries.indexOf(viewMode),
                onSelect = { idx -> onSetViewMode(CompareViewMode.entries[idx]) },
                height = 36.dp
            )

            if (showSearchBar) {
                OutlinedTextField(
                    value = searchQuery,
                    onValueChange = onSearchQueryChange,
                    placeholder = { Text("筛选章节或页码", fontSize = 13.sp) },
                    singleLine = true,
                    shape = RoundedCornerShape(10.dp),
                    modifier = Modifier.fillMaxWidth()
                )
            }

            // Native PdfRenderer Preview Panel
            if (viewMode == CompareViewMode.SPLIT || viewMode == CompareViewMode.PAGE) {
                val previewModifier = if (viewMode == CompareViewMode.PAGE) {
                    Modifier
                        .fillMaxWidth()
                        .weight(1f)
                } else {
                    Modifier
                        .fillMaxWidth()
                        .height(190.dp)
                }
                PdfPreviewCard(
                    bitmap = previewBitmap,
                    isRendering = isRenderingPage,
                    currentPage = session.currentPreviewPage,
                    totalPages = session.totalPages,
                    onPrevPage = { onStepPage(-1) },
                    onNextPage = { onStepPage(1) },
                    modifier = previewModifier
                )
            }

            if (viewMode != CompareViewMode.PAGE) {
                // Amber Offset Stepper Bar
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(12.dp),
                    color = ext.amberContainer,
                    border = BorderStroke(1.dp, ext.amberBorder)
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 7.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Text(
                                text = "偏移",
                                fontSize = 13.sp,
                                fontWeight = FontWeight.Bold,
                                color = ext.onAmberContainer
                            )
                            OffsetStepButton(label = "−", onClick = { onAdjustOffset(-1) })
                            Surface(
                                shape = RoundedCornerShape(8.dp),
                                color = ext.cardSurface,
                                border = BorderStroke(1.dp, ext.amberBorder)
                            ) {
                                Text(
                                    text = OutlineLogic.formatOffset(session.offset),
                                    style = InkMarkMonoStyles.offsetValue,
                                    color = ext.onAmberContainer,
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp)
                                )
                            }
                            OffsetStepButton(label = "+", onClick = { onAdjustOffset(1) })
                        }

                        Surface(
                            shape = RoundedCornerShape(999.dp),
                            color = ext.cardSurface.copy(alpha = 0.8f),
                            border = BorderStroke(1.dp, ext.amberBorder)
                        ) {
                            Text(
                                text = "P.1→${(1 + session.offset).coerceAtLeast(1)}",
                                style = InkMarkMonoStyles.badge,
                                color = ext.onAmberContainer,
                                modifier = Modifier.padding(horizontal = 9.dp, vertical = 4.dp)
                            )
                        }
                    }
                }

                // Compact metrics & actions row
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(7.dp)
                    ) {
                        Text(
                            text = "${session.nodes.size} 条",
                            style = InkMarkMonoStyles.pageNumber.copy(fontWeight = FontWeight.SemiBold),
                            color = scheme.onSurfaceVariant
                        )
                        if (session.anomalyCount > 0) {
                            InkPillBadge(
                                text = "${session.anomalyCount} 异常",
                                tone = PillTone.WARN,
                                leadingIcon = Icons.Rounded.WarningAmber,
                                modifier = Modifier.clickable(onClick = onJumpFirstAnomaly)
                            )
                        }
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        if (isEditMode) {
                            InkSelectableChip(
                                label = "新增",
                                selected = false,
                                leadingIcon = Icons.Rounded.Add,
                                onClick = { showAddDialog = true }
                            )
                        }
                        InkSelectableChip(
                            label = if (isEditMode) "完成" else "编辑",
                            selected = isEditMode,
                            leadingIcon = Icons.Rounded.Edit,
                            onClick = onToggleEdit
                        )
                        InkSelectableChip(
                            label = "重识",
                            selected = false,
                            leadingIcon = Icons.Rounded.AutoAwesome,
                            onClick = onReRecognize
                        )
                    }
                }

                // Outline list card
                InkCard(modifier = Modifier.weight(1f)) {
                    if (visibleNodes.isEmpty()) {
                        Box(
                            modifier = Modifier.fillMaxSize(),
                            contentAlignment = Alignment.Center
                        ) {
                            InkOutlinePillButton(
                                text = "新增条目",
                                icon = Icons.Rounded.Add,
                                onClick = { showAddDialog = true }
                            )
                        }
                    } else {
                        LazyColumn(
                            modifier = Modifier
                                .fillMaxSize()
                                .padding(horizontal = 6.dp, vertical = 6.dp),
                            verticalArrangement = Arrangement.spacedBy(2.dp)
                        ) {
                            itemsIndexed(visibleNodes, key = { _, it -> it.id }) { idx, node ->
                                OutlineRow(
                                    node = node,
                                    isActivePage = node.pdfPage == session.currentPreviewPage,
                                    isEditMode = isEditMode,
                                    canMoveUp = idx > 0,
                                    canMoveDown = idx < visibleNodes.lastIndex,
                                    onClick = { onJumpToPage(node.pdfPage) },
                                    onEdit = { editingNode = node },
                                    onCycleLevel = { onCycleLevel(node.id) },
                                    onMoveUp = { onMoveNode(node.id, -1) },
                                    onMoveDown = { onMoveNode(node.id, 1) },
                                    onDelete = { onDeleteNode(node.id) }
                                )
                            }
                        }
                    }
                }
            }
        }

        // Sticky bottom action bar: 保存 / 另存为
        HorizontalDivider(thickness = 1.dp, color = ext.border)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(ext.cardSurface)
                .padding(horizontal = 16.dp, vertical = 10.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            InkOutlinePillButton(
                text = "另存为",
                icon = Icons.Rounded.FileDownload,
                onClick = onSaveAs,
                height = 44.dp,
                cornerRadius = 14.dp,
                modifier = Modifier.weight(1f)
            )
            InkPrimaryPillButton(
                text = "保存 (${session.nodes.size})",
                icon = Icons.Rounded.Save,
                onClick = onSave,
                height = 44.dp,
                cornerRadius = 14.dp,
                modifier = Modifier.weight(1.35f)
            )
        }
    }

    // Add / Edit Node Dialog
    if (session != null && (showAddDialog || editingNode != null)) {
        TocNodeEditDialog(
            initial = editingNode,
            defaultPage = session.currentPreviewPage,
            maxPage = session.totalPages,
            onDismiss = {
                showAddDialog = false
                editingNode = null
            },
            onConfirm = { title, level, page ->
                val target = editingNode
                if (target != null) {
                    onUpdateNode(target.id, title, level, page)
                } else {
                    onAddNode(title, level, page)
                }
                showAddDialog = false
                editingNode = null
            }
        )
    }
}

@Composable
private fun PdfPreviewCard(
    bitmap: Bitmap?,
    isRendering: Boolean,
    currentPage: Int,
    totalPages: Int,
    onPrevPage: () -> Unit,
    onNextPage: () -> Unit,
    modifier: Modifier = Modifier
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme
    InkCard(modifier = modifier) {
        Column(modifier = Modifier.fillMaxSize()) {
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .background(ext.paperSheet),
                contentAlignment = Alignment.Center
            ) {
                if (bitmap != null) {
                    Image(
                        bitmap = bitmap.asImageBitmap(),
                        contentDescription = "PDF P.$currentPage",
                        contentScale = ContentScale.Fit,
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(6.dp)
                    )
                } else if (isRendering) {
                    InkSpinningArc(size = 22.dp, color = scheme.secondary)
                } else {
                    Text(
                        text = "P.$currentPage",
                        style = InkMarkMonoStyles.offsetValue,
                        color = ext.paperMuted
                    )
                }
            }
            HorizontalDivider(thickness = 1.dp, color = ext.border)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .height(34.dp)
                    .background(ext.lowSurface)
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                IconButton(
                    onClick = onPrevPage,
                    enabled = currentPage > 1,
                    modifier = Modifier.size(28.dp)
                ) {
                    Icon(
                        imageVector = Icons.Rounded.ChevronLeft,
                        contentDescription = "上一页",
                        modifier = Modifier.size(18.dp)
                    )
                }
                Text(
                    text = "P.$currentPage / ${totalPages.coerceAtLeast(1)}",
                    style = InkMarkMonoStyles.pageNumber.copy(fontWeight = FontWeight.SemiBold),
                    color = scheme.onSurface
                )
                IconButton(
                    onClick = onNextPage,
                    enabled = currentPage < totalPages,
                    modifier = Modifier.size(28.dp)
                ) {
                    Icon(
                        imageVector = Icons.Rounded.ChevronRight,
                        contentDescription = "下一页",
                        modifier = Modifier.size(18.dp)
                    )
                }
            }
        }
    }
}

@Composable
private fun OffsetStepButton(
    label: String,
    onClick: () -> Unit
) {
    val ext = InkMarkTheme.extended
    Surface(
        modifier = Modifier
            .size(30.dp)
            .clip(RoundedCornerShape(8.dp))
            .clickable(onClick = onClick),
        shape = RoundedCornerShape(8.dp),
        color = ext.cardSurface,
        border = BorderStroke(1.dp, ext.amberBorder)
    ) {
        Box(contentAlignment = Alignment.Center) {
            Text(
                text = label,
                fontSize = 15.sp,
                fontWeight = FontWeight.Bold,
                color = ext.onAmberContainer
            )
        }
    }
}

@Composable
private fun OutlineRow(
    node: TocItem,
    isActivePage: Boolean,
    isEditMode: Boolean,
    canMoveUp: Boolean,
    canMoveDown: Boolean,
    onClick: () -> Unit,
    onEdit: () -> Unit,
    onCycleLevel: () -> Unit,
    onMoveUp: () -> Unit,
    onMoveDown: () -> Unit,
    onDelete: () -> Unit
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme
    val indent = when (node.level) {
        1 -> 8.dp
        2 -> 24.dp
        else -> 38.dp
    }
    val rowBg = when {
        node.hasIssue -> ext.amberContainer.copy(alpha = 0.82f)
        isActivePage -> scheme.secondaryContainer.copy(alpha = 0.45f)
        else -> Color.Transparent
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(RoundedCornerShape(8.dp))
            .background(rowBg)
            .clickable(onClick = if (isEditMode) onEdit else onClick)
            .padding(start = indent, end = 8.dp, top = 7.dp, bottom = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        if (isEditMode) {
            Surface(
                modifier = Modifier
                    .clip(RoundedCornerShape(5.dp))
                    .clickable(onClick = onCycleLevel),
                shape = RoundedCornerShape(5.dp),
                color = scheme.secondaryContainer
            ) {
                Text(
                    text = "H${node.level.coerceIn(1, 3)}",
                    style = InkMarkMonoStyles.badge.copy(fontSize = 10.sp),
                    color = scheme.onSecondaryContainer,
                    modifier = Modifier.padding(horizontal = 5.dp, vertical = 2.dp)
                )
            }
        }

        Text(
            text = node.title,
            fontSize = when (node.level) {
                1 -> 13.sp
                2 -> 12.5.sp
                else -> 11.5.sp
            },
            fontWeight = if (node.level <= 1 || node.hasIssue) FontWeight.Bold else FontWeight.Normal,
            color = when {
                node.hasIssue -> ext.onAmberContainer
                node.level >= 3 -> scheme.onSurfaceVariant
                else -> scheme.onSurface
            },
            maxLines = 1,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false)
        )

        if (!isEditMode) {
            InkDottedLeader(modifier = Modifier.weight(1f))
            if (node.hasIssue) {
                Icon(
                    imageVector = Icons.Rounded.WarningAmber,
                    contentDescription = null,
                    tint = ext.onAmberContainer,
                    modifier = Modifier.size(13.dp)
                )
            }
            Text(
                text = "P.${node.pdfPage}",
                style = InkMarkMonoStyles.pageNumber.copy(
                    fontWeight = if (node.level <= 1 || node.hasIssue) FontWeight.Bold else FontWeight.Medium
                ),
                color = if (node.hasIssue) ext.onAmberContainer else scheme.secondary
            )
        } else {
            Spacer(Modifier.weight(1f))
            Text(
                text = "P.${node.pdfPage}",
                style = InkMarkMonoStyles.badge,
                color = scheme.secondary
            )
            IconButton(onClick = onMoveUp, enabled = canMoveUp, modifier = Modifier.size(24.dp)) {
                Icon(Icons.Rounded.ArrowUpward, contentDescription = "上移", modifier = Modifier.size(14.dp))
            }
            IconButton(onClick = onMoveDown, enabled = canMoveDown, modifier = Modifier.size(24.dp)) {
                Icon(Icons.Rounded.ArrowDownward, contentDescription = "下移", modifier = Modifier.size(14.dp))
            }
            IconButton(onClick = onDelete, modifier = Modifier.size(24.dp)) {
                Icon(
                    Icons.Rounded.DeleteOutline,
                    contentDescription = "删除",
                    tint = scheme.error,
                    modifier = Modifier.size(15.dp)
                )
            }
        }
    }
}

@Composable
private fun TocNodeEditDialog(
    initial: TocItem?,
    defaultPage: Int,
    maxPage: Int,
    onDismiss: () -> Unit,
    onConfirm: (String, Int, Int) -> Unit
) {
    var title by remember(initial) { mutableStateOf(initial?.title ?: "") }
    var level by remember(initial) { mutableIntStateOf(initial?.level ?: 1) }
    var pageText by remember(initial) { mutableStateOf((initial?.pdfPage ?: defaultPage).toString()) }

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(if (initial == null) "新增条目" else "编辑条目", fontSize = 16.sp, fontWeight = FontWeight.Bold) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = title,
                    onValueChange = { title = it },
                    label = { Text("标题") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    listOf(1, 2, 3).forEach { lvl ->
                        InkSelectableChip(
                            label = "H$lvl",
                            selected = level == lvl,
                            isMono = true,
                            onClick = { level = lvl }
                        )
                    }
                }
                OutlinedTextField(
                    value = pageText,
                    onValueChange = { pageText = it.filter(Char::isDigit) },
                    label = { Text("PDF 页码 (1-$maxPage)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    val p = (pageText.toIntOrNull() ?: defaultPage).coerceIn(1, maxPage.coerceAtLeast(1))
                    onConfirm(title, level, p)
                }
            ) {
                Text("确定")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("取消")
            }
        }
    )
}
