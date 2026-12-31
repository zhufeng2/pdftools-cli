package com.inkmark.pdf.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.FormatListBulleted
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.BarChart
import androidx.compose.material.icons.rounded.FolderOpen
import androidx.compose.material.icons.rounded.Settings
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.inkmark.pdf.model.BatchItem
import com.inkmark.pdf.model.BatchItemStatus
import com.inkmark.pdf.model.OutlineLogic
import com.inkmark.pdf.ui.components.InkCard
import com.inkmark.pdf.ui.components.InkOutlinePillButton
import com.inkmark.pdf.ui.components.InkPillBadge
import com.inkmark.pdf.ui.components.InkPrimaryPillButton
import com.inkmark.pdf.ui.components.InkSegmentedBar
import com.inkmark.pdf.ui.components.InkShimmerProgressBar
import com.inkmark.pdf.ui.components.InkSpinningArc
import com.inkmark.pdf.ui.components.InkTopBarShell
import com.inkmark.pdf.ui.components.PillTone
import com.inkmark.pdf.ui.theme.InkMarkMonoStyles
import com.inkmark.pdf.ui.theme.InkMarkTheme
import java.util.Locale
import kotlin.math.roundToInt

@Composable
fun BatchScreen(
    items: List<BatchItem>,
    isRunning: Boolean,
    elapsedMs: Long,
    overallProgress: Float,
    completedCount: Int,
    successCount: Int,
    totalBookmarks: Int,
    showStatsTab: Boolean,
    onBack: () -> Unit,
    onSetShowStats: (Boolean) -> Unit,
    onAddFiles: () -> Unit,
    onOpenSettings: () -> Unit,
    onStart: () -> Unit,
    onStop: () -> Unit,
    onRetryFailed: () -> Unit,
    onOpenItem: (BatchItem) -> Unit
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme

    val finishedCount = items.count { it.status != BatchItemStatus.QUEUED && it.status != BatchItemStatus.RUNNING }
    val successRate = if (finishedCount > 0) {
        (completedCount.toFloat() / finishedCount.toFloat()) * 100f
    } else {
        0f
    }
    val elapsedLabel = String.format(Locale.US, "%.1fs", elapsedMs / 1000.0)
    val errorCount = items.count { it.status == BatchItemStatus.ERROR }

    val doneItems = items.filter { it.status == BatchItemStatus.DONE }
    val llmPct = if (doneItems.isEmpty()) 0 else (doneItems.count { it.engineTag == "LLM" } * 100 / doneItems.size)
    val ocrPct = if (doneItems.isEmpty()) 0 else (doneItems.count { it.engineTag == "OCR" } * 100 / doneItems.size)
    val rulePct = if (doneItems.isEmpty()) 0 else (100 - llmPct - ocrPct).coerceAtLeast(0)

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(scheme.background)
    ) {
        InkTopBarShell(
            leading = {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(2.dp)
                ) {
                    IconButton(onClick = onBack) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                            contentDescription = "返回",
                            tint = scheme.onSurfaceVariant
                        )
                    }
                    Text(
                        text = "批量",
                        fontSize = 17.sp,
                        fontWeight = FontWeight.Bold,
                        color = scheme.onBackground
                    )
                }
            },
            trailing = {
                IconButton(onClick = onAddFiles) {
                    Icon(
                        imageVector = Icons.Rounded.Add,
                        contentDescription = "添加",
                        tint = scheme.onSurfaceVariant
                    )
                }
                IconButton(onClick = onOpenSettings) {
                    Icon(
                        imageVector = Icons.Rounded.Settings,
                        contentDescription = "设置",
                        tint = scheme.onSurfaceVariant
                    )
                }
            }
        )

        Column(
            modifier = Modifier
                .weight(1f)
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            // Compact 2x2 KPI grid
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    KpiCard(
                        title = "成功率",
                        value = if (finishedCount > 0) String.format(Locale.US, "%.1f%%", successRate) else "—",
                        valueColor = ext.success,
                        modifier = Modifier.weight(1f)
                    )
                    KpiCard(
                        title = "完成",
                        value = "$completedCount/${items.size}",
                        valueColor = scheme.secondary,
                        modifier = Modifier.weight(1f)
                    )
                }
                Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                    KpiCard(
                        title = "书签",
                        value = "$totalBookmarks",
                        valueColor = scheme.onSurface,
                        modifier = Modifier.weight(1f)
                    )
                    KpiCard(
                        title = "耗时",
                        value = elapsedLabel,
                        valueColor = scheme.onSurface,
                        modifier = Modifier.weight(1f)
                    )
                }
            }

            // Segmented switcher: 队列 / 统计
            InkSegmentedBar(
                options = listOf(
                    "队列" to Icons.AutoMirrored.Rounded.FormatListBulleted,
                    "统计" to Icons.Rounded.BarChart
                ),
                selectedIndex = if (showStatsTab) 1 else 0,
                onSelect = { onSetShowStats(it == 1) },
                height = 38.dp
            )

            // Overall animated shimmer progress card
            InkCard {
                Column(
                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    val overallPct = (overallProgress * 100f).roundToInt()
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(7.dp)
                        ) {
                            if (isRunning) {
                                InkSpinningArc(size = 14.dp, color = scheme.secondary)
                            }
                            Text(
                                text = if (isRunning) "处理中 $completedCount/${items.size}"
                                else if (items.isEmpty()) "待导入"
                                else "队列 $completedCount/${items.size}",
                                fontSize = 12.5.sp,
                                fontWeight = FontWeight.Bold,
                                color = scheme.secondary
                            )
                        }
                        Text(
                            text = "$overallPct%",
                            style = InkMarkMonoStyles.pageNumber.copy(fontWeight = FontWeight.Bold),
                            color = scheme.secondary
                        )
                    }

                    InkShimmerProgressBar(
                        progress = overallProgress,
                        height = 7.dp,
                        trackColor = scheme.primaryContainer,
                        fillColor = scheme.secondary,
                        animated = isRunning
                    )

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        LegendItem(color = scheme.secondary, label = "LLM $llmPct%")
                        LegendItem(color = ext.accentSky, label = "规则 $rulePct%")
                        LegendItem(color = ext.engineOcr, label = "OCR $ocrPct%")
                    }
                }
            }

            if (showStatsTab) {
                // Concise stats breakdown card
                InkCard(modifier = Modifier.weight(1f)) {
                    Column(
                        modifier = Modifier.padding(14.dp),
                        verticalArrangement = Arrangement.spacedBy(12.dp)
                    ) {
                        StatRow(label = "已写", value = "$successCount", valueColor = ext.success)
                        HorizontalDivider(color = ext.border)
                        StatRow(
                            label = "跳过",
                            value = "${items.count { it.status == BatchItemStatus.SKIPPED }}",
                            valueColor = scheme.onSurfaceVariant
                        )
                        HorizontalDivider(color = ext.border)
                        StatRow(label = "异常", value = "$errorCount", valueColor = scheme.error)
                        HorizontalDivider(color = ext.border)
                        StatRow(
                            label = "等待",
                            value = "${items.count { it.status == BatchItemStatus.QUEUED }}",
                            valueColor = scheme.secondary
                        )
                    }
                }
            } else {
                // Queue list card
                InkCard(modifier = Modifier.weight(1f)) {
                    if (items.isEmpty()) {
                        Box(
                            modifier = Modifier.fillMaxSize(),
                            contentAlignment = Alignment.Center
                        ) {
                            InkPrimaryPillButton(
                                text = "批量导入",
                                icon = Icons.Rounded.FolderOpen,
                                onClick = onAddFiles
                            )
                        }
                    } else {
                        LazyColumn(modifier = Modifier.fillMaxSize()) {
                            itemsIndexed(items, key = { _, it -> it.id }) { idx, item ->
                                if (idx > 0) {
                                    HorizontalDivider(thickness = 1.dp, color = ext.border)
                                }
                                BatchQueueRow(
                                    item = item,
                                    onClick = { onOpenItem(item) }
                                )
                            }
                        }
                    }
                }
            }

            // Bottom control bar: 开始 / 停止 / 重试
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                if (isRunning) {
                    InkOutlinePillButton(
                        text = "停止",
                        onClick = onStop,
                        height = 44.dp,
                        cornerRadius = 14.dp,
                        modifier = Modifier.fillMaxWidth()
                    )
                } else {
                    if (errorCount > 0) {
                        InkOutlinePillButton(
                            text = "重试",
                            onClick = onRetryFailed,
                            height = 44.dp,
                            cornerRadius = 14.dp,
                            modifier = Modifier.weight(1f)
                        )
                    }
                    InkPrimaryPillButton(
                        text = "开始",
                        onClick = onStart,
                        enabled = items.isNotEmpty(),
                        height = 44.dp,
                        cornerRadius = 14.dp,
                        modifier = Modifier.weight(1.3f)
                    )
                }
            }
        }
    }
}

@Composable
private fun KpiCard(
    title: String,
    value: String,
    valueColor: Color,
    modifier: Modifier = Modifier
) {
    InkCard(modifier = modifier) {
        Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp)) {
            Text(
                text = title,
                fontSize = 12.sp,
                fontWeight = FontWeight.SemiBold,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
            Text(
                text = value,
                style = InkMarkMonoStyles.kpiValue,
                color = valueColor,
                modifier = Modifier.padding(top = 4.dp)
            )
        }
    }
}

@Composable
private fun LegendItem(color: Color, label: String) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp)
    ) {
        Box(
            modifier = Modifier
                .size(7.dp)
                .clip(CircleShape)
                .background(color)
        )
        Text(
            text = label,
            style = InkMarkMonoStyles.badge,
            color = MaterialTheme.colorScheme.onSurfaceVariant
        )
    }
}

@Composable
private fun StatRow(label: String, value: String, valueColor: Color) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(
            text = label,
            fontSize = 13.5.sp,
            fontWeight = FontWeight.SemiBold,
            color = MaterialTheme.colorScheme.onSurface
        )
        Text(
            text = value,
            style = InkMarkMonoStyles.offsetValue,
            color = valueColor
        )
    }
}

@Composable
private fun BatchQueueRow(
    item: BatchItem,
    onClick: () -> Unit
) {
    val scheme = MaterialTheme.colorScheme
    val isRunning = item.status == BatchItemStatus.RUNNING

    if (isRunning) {
        val pct = (item.progress * 100f).roundToInt()
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .background(scheme.secondaryContainer.copy(alpha = 0.42f))
                .clickable(onClick = onClick)
        ) {
            Box(
                modifier = Modifier
                    .width(3.dp)
                    .height(66.dp)
                    .background(scheme.secondary)
            )
            Column(
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .padding(end = 8.dp)
                    ) {
                        Text(
                            text = item.name,
                            fontSize = 13.sp,
                            fontWeight = FontWeight.Bold,
                            color = scheme.secondary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                        Text(
                            text = "${item.stageLabel} · $pct%",
                            style = InkMarkMonoStyles.badge,
                            color = scheme.secondary
                        )
                    }
                    Row(
                        modifier = Modifier
                            .clip(CircleShape)
                            .background(scheme.primaryContainer)
                            .padding(horizontal = 9.dp, vertical = 3.5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        InkSpinningArc(size = 11.dp, color = scheme.onPrimaryContainer, strokeWidth = 2.dp)
                        Text(
                            text = "$pct%",
                            style = InkMarkMonoStyles.badge,
                            color = scheme.onPrimaryContainer
                        )
                    }
                }
                InkShimmerProgressBar(
                    progress = item.progress,
                    height = 4.dp,
                    trackColor = scheme.primaryContainer,
                    fillColor = scheme.secondary,
                    animated = true
                )
            }
        }
    } else {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .clickable(onClick = onClick)
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp)
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = item.name,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    color = scheme.onSurface,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                val sub = when (item.status) {
                    BatchItemStatus.DONE -> "${item.entryCount} 条 · ${OutlineLogic.formatOffset(item.offset)}"
                    BatchItemStatus.SKIPPED -> "已跳过"
                    BatchItemStatus.ERROR -> item.error?.take(18) ?: "异常"
                    else -> item.stageLabel
                }
                Text(
                    text = sub,
                    style = InkMarkMonoStyles.badge,
                    color = if (item.status == BatchItemStatus.ERROR) scheme.error else scheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            InkPillBadge(
                text = item.status.label,
                tone = when (item.status) {
                    BatchItemStatus.DONE -> PillTone.OK
                    BatchItemStatus.SKIPPED -> PillTone.NEUTRAL
                    BatchItemStatus.ERROR -> PillTone.ERROR
                    else -> PillTone.BLUE
                }
            )
        }
    }
}
