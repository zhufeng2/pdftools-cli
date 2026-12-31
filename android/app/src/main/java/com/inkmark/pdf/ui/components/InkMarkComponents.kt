package com.inkmark.pdf.ui.components

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.inkmark.pdf.ui.theme.InkMarkMonoStyles
import com.inkmark.pdf.ui.theme.InkMarkTheme

enum class PillTone {
    NEUTRAL,
    BLUE,
    OK,
    WARN,
    ERROR
}

@Composable
fun InkPillBadge(
    text: String,
    tone: PillTone = PillTone.NEUTRAL,
    modifier: Modifier = Modifier,
    leadingIcon: ImageVector? = null,
    isMono: Boolean = false
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme
    val (bg, fg) = when (tone) {
        PillTone.NEUTRAL -> scheme.surfaceContainer to scheme.onSurfaceVariant
        PillTone.BLUE -> scheme.primaryContainer to scheme.onPrimaryContainer
        PillTone.OK -> ext.successContainer to ext.onSuccessContainer
        PillTone.WARN -> ext.amberContainer to ext.onAmberContainer
        PillTone.ERROR -> scheme.errorContainer to scheme.onErrorContainer
    }
    Row(
        modifier = modifier
            .clip(RoundedCornerShape(999.dp))
            .background(bg)
            .padding(horizontal = 9.dp, vertical = 3.5.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp)
    ) {
        if (leadingIcon != null) {
            Icon(
                imageVector = leadingIcon,
                contentDescription = null,
                tint = fg,
                modifier = Modifier.size(12.dp)
            )
        }
        Text(
            text = text,
            color = fg,
            style = if (isMono) InkMarkMonoStyles.badge else MaterialTheme.typography.labelSmall.copy(
                fontWeight = FontWeight.SemiBold
            ),
            maxLines = 1,
            overflow = TextOverflow.Ellipsis
        )
    }
}

@Composable
fun InkSegmentedBar(
    options: List<Pair<String, ImageVector?>>,
    selectedIndex: Int,
    onSelect: (Int) -> Unit,
    modifier: Modifier = Modifier,
    height: Dp = 40.dp
) {
    val scheme = MaterialTheme.colorScheme
    val ext = InkMarkTheme.extended
    Row(
        modifier = modifier
            .fillMaxWidth()
            .height(height)
            .clip(RoundedCornerShape(999.dp))
            .background(ext.cardSurface)
            .border(1.dp, ext.border, RoundedCornerShape(999.dp))
    ) {
        options.forEachIndexed { index, (label, icon) ->
            val selected = index == selectedIndex
            if (index > 0) {
                Box(
                    modifier = Modifier
                        .width(1.dp)
                        .fillMaxHeight()
                        .background(ext.border)
                )
            }
            Row(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .background(if (selected) scheme.secondaryContainer else Color.Transparent)
                    .clickable { onSelect(index) },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center
            ) {
                val fg = if (selected) scheme.onSecondaryContainer else scheme.onSurfaceVariant
                if (icon != null) {
                    Icon(
                        imageVector = icon,
                        contentDescription = null,
                        tint = fg,
                        modifier = Modifier.size(15.dp)
                    )
                    Spacer(Modifier.width(6.dp))
                }
                Text(
                    text = label,
                    color = fg,
                    fontSize = 13.sp,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1
                )
            }
        }
    }
}

@Composable
fun InkSelectableChip(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    leadingIcon: ImageVector? = null,
    isMono: Boolean = false
) {
    val scheme = MaterialTheme.colorScheme
    val ext = InkMarkTheme.extended
    Surface(
        modifier = modifier
            .height(32.dp)
            .clip(RoundedCornerShape(9.dp))
            .clickable(onClick = onClick),
        shape = RoundedCornerShape(9.dp),
        color = if (selected) scheme.secondaryContainer else ext.cardSurface,
        border = BorderStroke(
            width = 1.dp,
            color = if (selected) scheme.secondary else ext.border
        )
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 11.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp)
        ) {
            val fg = if (selected) scheme.onSecondaryContainer else scheme.onSurfaceVariant
            if (leadingIcon != null) {
                Icon(
                    imageVector = leadingIcon,
                    contentDescription = null,
                    tint = fg,
                    modifier = Modifier.size(13.dp)
                )
            }
            Text(
                text = label,
                color = fg,
                style = if (isMono) InkMarkMonoStyles.pageNumber.copy(fontWeight = FontWeight.SemiBold)
                else MaterialTheme.typography.labelMedium.copy(fontWeight = FontWeight.SemiBold),
                maxLines = 1
            )
        }
    }
}

@Composable
fun InkShimmerProgressBar(
    progress: Float,
    modifier: Modifier = Modifier,
    height: Dp = 7.dp,
    trackColor: Color = MaterialTheme.colorScheme.primaryContainer,
    fillColor: Color = MaterialTheme.colorScheme.secondary,
    animated: Boolean = true
) {
    val clamped = progress.coerceIn(0f, 1f)
    val transition = rememberInfiniteTransition(label = "shimmer")
    val sweep by transition.animateFloat(
        initialValue = -0.45f,
        targetValue = 1.45f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1450, easing = LinearEasing),
            repeatMode = RepeatMode.Restart
        ),
        label = "shimmerSweep"
    )

    Box(
        modifier = modifier
            .fillMaxWidth()
            .height(height)
            .clip(RoundedCornerShape(999.dp))
            .background(trackColor)
    ) {
        if (clamped > 0f) {
            Canvas(
                modifier = Modifier
                    .fillMaxWidth(clamped)
                    .fillMaxHeight()
                    .clip(RoundedCornerShape(999.dp))
            ) {
                drawRect(color = fillColor)
                if (animated && clamped < 1f) {
                    val shimmerWidth = (size.width * 0.42f).coerceAtLeast(36f)
                    val startX = sweep * (size.width + shimmerWidth) - shimmerWidth
                    drawRect(
                        brush = Brush.linearGradient(
                            colors = listOf(
                                Color.Transparent,
                                Color.White.copy(alpha = 0.45f),
                                Color.Transparent
                            ),
                            start = Offset(startX, 0f),
                            end = Offset(startX + shimmerWidth, 0f)
                        )
                    )
                }
            }
        }
    }
}

@Composable
fun InkSpinningArc(
    modifier: Modifier = Modifier,
    size: Dp = 15.dp,
    color: Color = MaterialTheme.colorScheme.secondary,
    strokeWidth: Dp = 2.2.dp
) {
    val transition = rememberInfiniteTransition(label = "spin")
    val angle by transition.animateFloat(
        initialValue = 0f,
        targetValue = 360f,
        animationSpec = infiniteRepeatable(
            animation = tween(durationMillis = 1050, easing = LinearEasing),
            repeatMode = RepeatMode.Restart
        ),
        label = "spinAngle"
    )
    Canvas(modifier = modifier.size(size)) {
        rotate(angle) {
            drawArc(
                color = color,
                startAngle = 0f,
                sweepAngle = 275f,
                useCenter = false,
                style = Stroke(width = strokeWidth.toPx(), cap = StrokeCap.Round)
            )
        }
    }
}

@Composable
fun InkCard(
    modifier: Modifier = Modifier,
    lowSurface: Boolean = false,
    content: @Composable () -> Unit
) {
    val ext = InkMarkTheme.extended
    Surface(
        modifier = modifier.fillMaxWidth(),
        shape = RoundedCornerShape(14.dp),
        color = if (lowSurface) ext.lowSurface else ext.cardSurface,
        border = BorderStroke(1.dp, ext.border)
    ) {
        content()
    }
}

@Composable
fun InkPrimaryPillButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    height: Dp = 46.dp,
    cornerRadius: Dp = 999.dp,
    enabled: Boolean = true
) {
    val ext = InkMarkTheme.extended
    val bg = if (enabled) ext.accentSky else ext.lowSurface
    val fg = if (enabled) ext.inkNavy else MaterialTheme.colorScheme.onSurfaceVariant
    Surface(
        modifier = modifier
            .height(height)
            .clip(RoundedCornerShape(cornerRadius))
            .clickable(enabled = enabled, onClick = onClick),
        shape = RoundedCornerShape(cornerRadius),
        color = bg
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 16.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center
        ) {
            if (icon != null) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = fg,
                    modifier = Modifier.size(18.dp)
                )
                Spacer(Modifier.width(8.dp))
            }
            Text(
                text = text,
                color = fg,
                fontSize = 14.sp,
                fontWeight = FontWeight.Bold,
                maxLines = 1
            )
        }
    }
}

@Composable
fun InkOutlinePillButton(
    text: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector? = null,
    height: Dp = 42.dp,
    cornerRadius: Dp = 999.dp,
    enabled: Boolean = true
) {
    val scheme = MaterialTheme.colorScheme
    val ext = InkMarkTheme.extended
    Surface(
        modifier = modifier
            .height(height)
            .clip(RoundedCornerShape(cornerRadius))
            .clickable(enabled = enabled, onClick = onClick),
        shape = RoundedCornerShape(cornerRadius),
        color = ext.lowSurface,
        border = BorderStroke(1.dp, ext.border)
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.Center
        ) {
            val fg = if (enabled) scheme.secondary else scheme.onSurfaceVariant
            if (icon != null) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = fg,
                    modifier = Modifier.size(16.dp)
                )
                Spacer(Modifier.width(7.dp))
            }
            Text(
                text = text,
                color = fg,
                fontSize = 13.5.sp,
                fontWeight = FontWeight.SemiBold,
                maxLines = 1
            )
        }
    }
}

@Composable
fun InkDottedLeader(modifier: Modifier = Modifier) {
    val color = InkMarkTheme.extended.border
    Canvas(
        modifier = modifier
            .height(2.dp)
            .padding(horizontal = 4.dp)
    ) {
        val dotGap = 4.dp.toPx()
        var x = 0f
        val y = size.height / 2f
        while (x < size.width) {
            drawCircle(color = color, radius = 0.85.dp.toPx(), center = Offset(x, y))
            x += dotGap
        }
    }
}

@Composable
fun InkTopBarShell(
    leading: @Composable () -> Unit,
    trailing: @Composable () -> Unit = {}
) {
    val ext = InkMarkTheme.extended
    Column(modifier = Modifier.fillMaxWidth().background(ext.cardSurface)) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(54.dp)
                .padding(horizontal = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceBetween
        ) {
            Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                leading()
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp)
            ) {
                trailing()
            }
        }
        HorizontalDivider(thickness = 1.dp, color = ext.border)
    }
}

@Composable
fun InkIconCircleBadge(
    icon: ImageVector,
    background: Color,
    tint: Color,
    size: Dp = 30.dp,
    iconSize: Dp = 16.dp
) {
    Box(
        modifier = Modifier
            .size(size)
            .clip(CircleShape)
            .background(background),
        contentAlignment = Alignment.Center
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(iconSize)
        )
    }
}
