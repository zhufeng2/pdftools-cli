package com.inkmark.pdf.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.ContentCut
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.FileDownload
import androidx.compose.material.icons.rounded.HealthAndSafety
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.inkmark.pdf.model.AuditSummary
import com.inkmark.pdf.model.DocumentSession
import com.inkmark.pdf.model.SplitChapterItem
import com.inkmark.pdf.model.SplitSummary
import com.inkmark.pdf.ui.components.InkCard
import com.inkmark.pdf.ui.components.InkOutlinePillButton
import com.inkmark.pdf.ui.components.InkPillBadge
import com.inkmark.pdf.ui.components.InkPrimaryPillButton
import com.inkmark.pdf.ui.components.InkSelectableChip
import com.inkmark.pdf.ui.components.InkSpinningArc
import com.inkmark.pdf.ui.components.InkTopBarShell
import com.inkmark.pdf.ui.components.PillTone
import com.inkmark.pdf.ui.theme.InkMarkMonoStyles
import com.inkmark.pdf.ui.theme.InkMarkTheme

@Composable
fun SplitScreen(
    activeSession: DocumentSession?,
    level: Int,
    busy: Boolean,
    summary: SplitSummary?,
    error: String?,
    onBack: () -> Unit,
    onSelectLevel: (Int) -> Unit,
    onPickPdfToSplit: () -> Unit,
    onSplitCurrent: () -> Unit,
    onExportChapter: (SplitChapterItem) -> Unit
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(scheme.background)
    ) {
        InkTopBarShell(
            leading = {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    IconButton(onClick = onBack, modifier = Modifier.size(34.dp)) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                            contentDescription = "返回",
                            tint = scheme.onSurface
                        )
                    }
                    Text(
                        text = "拆分",
                        fontSize = 17.sp,
                        fontWeight = FontWeight.Bold,
                        color = scheme.onSurface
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
            InkCard {
                Column(
                    modifier = Modifier.padding(14.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Text(
                            text = "按层级",
                            fontSize = 13.5.sp,
                            fontWeight = FontWeight.Bold,
                            color = scheme.onSurface
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(7.dp)) {
                            listOf(1, 2, 3).forEach { lvl ->
                                InkSelectableChip(
                                    label = "H$lvl",
                                    selected = level == lvl,
                                    isMono = true,
                                    onClick = { onSelectLevel(lvl) }
                                )
                            }
                        }
                    }

                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        if (activeSession != null) {
                            InkPrimaryPillButton(
                                text = "拆分当前",
                                icon = Icons.Rounded.ContentCut,
                                enabled = !busy,
                                onClick = onSplitCurrent,
                                height = 42.dp,
                                modifier = Modifier.weight(1f)
                            )
                        }
                        InkOutlinePillButton(
                            text = "选择 PDF",
                            icon = Icons.Rounded.Description,
                            enabled = !busy,
                            onClick = onPickPdfToSplit,
                            height = 42.dp,
                            modifier = Modifier.weight(1f)
                        )
                    }
                }
            }

            if (busy) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(20.dp),
                    contentAlignment = Alignment.Center
                ) {
                    InkSpinningArc(size = 24.dp, color = scheme.secondary)
                }
            }

            if (error != null) {
                InkPillBadge(text = error, tone = PillTone.WARN)
            }

            if (summary != null) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = summary.fileName,
                        fontSize = 13.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = scheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f)
                    )
                    InkPillBadge(
                        text = "${summary.chapters.size} 份",
                        tone = PillTone.OK,
                        isMono = true
                    )
                }

                InkCard(modifier = Modifier.weight(1f)) {
                    LazyColumn(modifier = Modifier.fillMaxSize()) {
                        itemsIndexed(summary.chapters) { idx, ch ->
                            if (idx > 0) HorizontalDivider(thickness = 1.dp, color = ext.border)
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(horizontal = 14.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = ch.title,
                                        fontSize = 13.sp,
                                        fontWeight = FontWeight.SemiBold,
                                        color = scheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                    Text(
                                        text = "P.${ch.startPage}-${ch.endPage} · ${ch.pageCount} 页",
                                        style = InkMarkMonoStyles.badge,
                                        color = scheme.onSurfaceVariant
                                    )
                                }
                                InkOutlinePillButton(
                                    text = "导出",
                                    icon = Icons.Rounded.FileDownload,
                                    height = 32.dp,
                                    onClick = { onExportChapter(ch) }
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun AuditScreen(
    activeSession: DocumentSession?,
    busy: Boolean,
    summary: AuditSummary?,
    onBack: () -> Unit,
    onPickPdfToAudit: () -> Unit,
    onAuditCurrent: () -> Unit
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme

    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(scheme.background)
    ) {
        InkTopBarShell(
            leading = {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    IconButton(onClick = onBack, modifier = Modifier.size(34.dp)) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Rounded.ArrowBack,
                            contentDescription = "返回",
                            tint = scheme.onSurface
                        )
                    }
                    Text(
                        text = "体检",
                        fontSize = 17.sp,
                        fontWeight = FontWeight.Bold,
                        color = scheme.onSurface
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
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                if (activeSession != null) {
                    InkPrimaryPillButton(
                        text = "体检当前",
                        icon = Icons.Rounded.HealthAndSafety,
                        enabled = !busy,
                        onClick = onAuditCurrent,
                        height = 42.dp,
                        modifier = Modifier.weight(1f)
                    )
                }
                InkOutlinePillButton(
                    text = "选择 PDF",
                    icon = Icons.Rounded.Description,
                    enabled = !busy,
                    onClick = onPickPdfToAudit,
                    height = 42.dp,
                    modifier = Modifier.weight(1f)
                )
            }

            if (busy) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(24.dp),
                    contentAlignment = Alignment.Center
                ) {
                    InkSpinningArc(size = 24.dp, color = scheme.secondary)
                }
            }

            if (summary != null) {
                InkCard {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(14.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Text(
                            text = summary.fileName,
                            fontSize = 14.sp,
                            fontWeight = FontWeight.Bold,
                            color = scheme.onSurface,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier
                                .weight(1f)
                                .padding(end = 10.dp)
                        )
                        InkPillBadge(
                            text = if (summary.healthy) "健康" else "待修复",
                            tone = if (summary.healthy) PillTone.OK else PillTone.WARN
                        )
                    }
                }

                // 2x2 Metrics
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        AuditMetricCard(
                            title = "页数",
                            value = "${summary.totalPages}",
                            modifier = Modifier.weight(1f)
                        )
                        AuditMetricCard(
                            title = "书签",
                            value = "${summary.bookmarkCount}",
                            modifier = Modifier.weight(1f)
                        )
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        AuditMetricCard(
                            title = "页码标签",
                            value = "${summary.pageLabelCount}",
                            modifier = Modifier.weight(1f)
                        )
                        AuditMetricCard(
                            title = "异常",
                            value = "${summary.invalidTargets + summary.nonMonotonic}",
                            modifier = Modifier.weight(1f)
                        )
                    }
                }

                if (summary.issues.isNotEmpty()) {
                    InkCard {
                        Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            summary.issues.forEachIndexed { idx, issue ->
                                if (idx > 0) HorizontalDivider(thickness = 1.dp, color = ext.border)
                                Text(
                                    text = issue,
                                    style = InkMarkMonoStyles.pageNumber,
                                    color = ext.onAmberContainer
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AuditMetricCard(
    title: String,
    value: String,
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
                color = MaterialTheme.colorScheme.onSurface,
                modifier = Modifier.padding(top = 4.dp)
            )
        }
    }
}
