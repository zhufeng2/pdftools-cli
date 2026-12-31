package com.inkmark.pdf.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.RadioButtonUnchecked
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.inkmark.pdf.model.RecognitionState
import com.inkmark.pdf.model.StepStatus
import com.inkmark.pdf.ui.components.InkCard
import com.inkmark.pdf.ui.components.InkDottedLeader
import com.inkmark.pdf.ui.components.InkOutlinePillButton
import com.inkmark.pdf.ui.components.InkPillBadge
import com.inkmark.pdf.ui.components.InkPrimaryPillButton
import com.inkmark.pdf.ui.components.InkShimmerProgressBar
import com.inkmark.pdf.ui.components.InkSpinningArc
import com.inkmark.pdf.ui.components.PillTone
import com.inkmark.pdf.ui.theme.InkMarkMonoStyles
import com.inkmark.pdf.ui.theme.InkMarkTheme
import kotlin.math.roundToInt

@Composable
fun RecognizingOverlay(
    state: RecognitionState,
    onCancel: () -> Unit,
    onCompare: () -> Unit
) {
    if (!state.active) return

    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme
    val pct = (state.progress.coerceIn(0f, 1f) * 100f).roundToInt()

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(Color(0x6B12141A))
            .clickable(
                indication = null,
                interactionSource = remember { MutableInteractionSource() },
                onClick = {}
            ),
        contentAlignment = Alignment.BottomCenter
    ) {
        Surface(
            modifier = Modifier.fillMaxWidth(),
            shape = RoundedCornerShape(topStart = 22.dp, topEnd = 22.dp),
            color = ext.cardSurface
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 18.dp, vertical = 14.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp)
            ) {
                // Sheet handle
                Box(
                    modifier = Modifier
                        .align(Alignment.CenterHorizontally)
                        .width(36.dp)
                        .height(4.dp)
                        .clip(RoundedCornerShape(999.dp))
                        .background(ext.border)
                )

                // Header: filename + model pill + percent badge
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.Top
                ) {
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .padding(end = 10.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        Text(
                            text = state.fileName,
                            fontSize = 15.5.sp,
                            fontWeight = FontWeight.Bold,
                            color = scheme.onSurface,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                        InkPillBadge(
                            text = state.modelTag.ifBlank { "离线规则" },
                            tone = PillTone.NEUTRAL,
                            isMono = true
                        )
                    }
                    InkPillBadge(
                        text = "$pct%",
                        tone = if (state.error != null) PillTone.WARN else PillTone.BLUE,
                        isMono = true
                    )
                }

                // Shimmer progress bar
                InkShimmerProgressBar(
                    progress = state.progress,
                    height = 6.dp,
                    fillColor = ext.accentSky,
                    trackColor = scheme.surfaceContainerHigh,
                    animated = state.progress < 1f
                )

                // 3 concise steps
                InkCard(lowSurface = true) {
                    Column {
                        state.steps.forEachIndexed { idx, step ->
                            if (idx > 0) {
                                HorizontalDivider(thickness = 1.dp, color = ext.border)
                            }
                            val isRunning = step.status == StepStatus.RUNNING
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .background(if (isRunning) ext.cardSurface else Color.Transparent)
                                    .padding(horizontal = 14.dp, vertical = 11.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween
                            ) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(9.dp)
                                ) {
                                    when (step.status) {
                                        StepStatus.DONE -> Icon(
                                            imageVector = Icons.Rounded.Check,
                                            contentDescription = null,
                                            tint = ext.success,
                                            modifier = Modifier.size(15.dp)
                                        )
                                        StepStatus.RUNNING -> InkSpinningArc(
                                            size = 15.dp,
                                            color = scheme.secondary
                                        )
                                        StepStatus.PENDING -> Icon(
                                            imageVector = Icons.Rounded.RadioButtonUnchecked,
                                            contentDescription = null,
                                            tint = scheme.onSurfaceVariant,
                                            modifier = Modifier.size(14.dp)
                                        )
                                    }
                                    Text(
                                        text = "${step.index}. ${step.label}",
                                        fontSize = 13.sp,
                                        fontWeight = if (isRunning) FontWeight.Bold else FontWeight.SemiBold,
                                        color = if (isRunning) scheme.secondary else scheme.onSurface
                                    )
                                }
                                Text(
                                    text = step.detail,
                                    style = InkMarkMonoStyles.pageNumber.copy(
                                        fontWeight = FontWeight.SemiBold
                                    ),
                                    color = when (step.status) {
                                        StepStatus.DONE -> ext.success
                                        StepStatus.RUNNING -> scheme.secondary
                                        StepStatus.PENDING -> scheme.onSurfaceVariant
                                    }
                                )
                            }
                        }
                    }
                }

                // Error pill if any
                if (state.error != null) {
                    InkPillBadge(
                        text = state.error,
                        tone = PillTone.WARN
                    )
                }

                // Live preview rows
                if (state.previewNodes.isNotEmpty()) {
                    InkCard {
                        Column(
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            state.previewNodes.take(3).forEach { node ->
                                val isH1 = node.level <= 1
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(start = if (isH1) 0.dp else 14.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(7.dp)
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(4.dp))
                                            .background(
                                                if (isH1) scheme.secondaryContainer
                                                else scheme.surfaceContainerHigh
                                            )
                                            .padding(horizontal = 5.dp, vertical = 1.5.dp)
                                    ) {
                                        Text(
                                            text = "H${node.level.coerceIn(1, 3)}",
                                            style = InkMarkMonoStyles.badge.copy(fontSize = 10.sp),
                                            color = if (isH1) scheme.onSecondaryContainer else scheme.onSurfaceVariant
                                        )
                                    }
                                    Text(
                                        text = node.title,
                                        fontSize = if (isH1) 12.5.sp else 12.sp,
                                        fontWeight = if (isH1) FontWeight.Bold else FontWeight.Normal,
                                        color = scheme.onSurface,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f, fill = false)
                                    )
                                    InkDottedLeader(modifier = Modifier.weight(1f))
                                    Text(
                                        text = "P.${node.pdfPage}",
                                        style = InkMarkMonoStyles.pageNumber.copy(
                                            fontWeight = if (isH1) FontWeight.Bold else FontWeight.Medium
                                        ),
                                        color = scheme.secondary
                                    )
                                }
                            }
                        }
                    }
                }

                // Bottom actions: 取消 / 查看
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(bottom = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    InkOutlinePillButton(
                        text = "取消",
                        onClick = onCancel,
                        height = 44.dp,
                        modifier = Modifier.weight(1f)
                    )
                    InkPrimaryPillButton(
                        text = "查看",
                        onClick = onCompare,
                        height = 44.dp,
                        enabled = state.progress >= 0.99f || state.previewNodes.isNotEmpty() || state.error != null,
                        modifier = Modifier.weight(1.3f)
                    )
                }
            }
        }
    }
}
