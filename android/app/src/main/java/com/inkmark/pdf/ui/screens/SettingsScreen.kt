package com.inkmark.pdf.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.Tune
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.input.VisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.inkmark.pdf.model.AppSettings
import com.inkmark.pdf.model.BUILTIN_MODEL_PRESETS
import com.inkmark.pdf.model.ConnectionTestState
import com.inkmark.pdf.model.LlmStrategy
import com.inkmark.pdf.model.ModelPreset
import com.inkmark.pdf.model.OutlineLogic
import com.inkmark.pdf.ui.components.InkCard
import com.inkmark.pdf.ui.components.InkOutlinePillButton
import com.inkmark.pdf.ui.components.InkPillBadge
import com.inkmark.pdf.ui.components.InkSelectableChip
import com.inkmark.pdf.ui.components.InkSpinningArc
import com.inkmark.pdf.ui.components.InkTopBarShell
import com.inkmark.pdf.ui.components.PillTone
import com.inkmark.pdf.ui.theme.InkMarkMonoStyles
import com.inkmark.pdf.ui.theme.InkMarkTheme

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SettingsScreen(
    settings: AppSettings,
    isNativeLoaded: Boolean,
    connectionTest: ConnectionTestState,
    onBack: () -> Unit,
    onSave: () -> Unit,
    onUpdateSettings: ((AppSettings) -> AppSettings) -> Unit,
    onApplyPreset: (ModelPreset) -> Unit,
    onTestConnection: () -> Unit
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme
    var showApiKey by remember { mutableStateOf(false) }
    var customModelMode by remember {
        mutableStateOf(BUILTIN_MODEL_PRESETS.none { it.model == settings.model })
    }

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
                        text = "设置",
                        fontSize = 17.sp,
                        fontWeight = FontWeight.Bold,
                        color = scheme.onSurface
                    )
                }
            },
            trailing = {
                Surface(
                    modifier = Modifier
                        .clip(RoundedCornerShape(999.dp))
                        .clickable {
                            onSave()
                            onBack()
                        },
                    shape = RoundedCornerShape(999.dp),
                    color = ext.accentSky
                ) {
                    Text(
                        text = "保存",
                        fontSize = 12.5.sp,
                        fontWeight = FontWeight.Bold,
                        color = ext.inkNavy,
                        modifier = Modifier.padding(horizontal = 15.dp, vertical = 6.dp)
                    )
                }
            }
        )

        Column(
            modifier = Modifier
                .weight(1f)
                .verticalScroll(rememberScrollState())
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            // LLM Card
            InkCard {
                Column(
                    modifier = Modifier.padding(15.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(7.dp)
                        ) {
                            Icon(
                                imageVector = Icons.Rounded.AutoAwesome,
                                contentDescription = null,
                                tint = scheme.secondary,
                                modifier = Modifier.size(16.dp)
                            )
                            Text(
                                text = "LLM",
                                fontSize = 14.5.sp,
                                fontWeight = FontWeight.Bold,
                                color = scheme.onSurface
                            )
                        }
                        Switch(
                            checked = settings.llmEnabled,
                            onCheckedChange = { checked ->
                                onUpdateSettings { it.copy(llmEnabled = checked) }
                            }
                        )
                    }

                    if (settings.llmEnabled) {
                        // 3 non-off strategies
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(7.dp),
                            verticalArrangement = Arrangement.spacedBy(7.dp)
                        ) {
                            LlmStrategy.entries.forEach { strategy ->
                                InkSelectableChip(
                                    label = strategy.label,
                                    selected = settings.llmStrategy == strategy,
                                    onClick = {
                                        onUpdateSettings { it.copy(llmStrategy = strategy) }
                                    }
                                )
                            }
                        }

                        HorizontalDivider(thickness = 1.dp, color = ext.border)

                        // Model presets + Custom
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(7.dp),
                            verticalArrangement = Arrangement.spacedBy(7.dp)
                        ) {
                            BUILTIN_MODEL_PRESETS.forEach { preset ->
                                InkSelectableChip(
                                    label = preset.label,
                                    selected = !customModelMode && settings.model == preset.model,
                                    isMono = true,
                                    onClick = {
                                        customModelMode = false
                                        onApplyPreset(preset)
                                    }
                                )
                            }
                            InkSelectableChip(
                                label = "自定义",
                                selected = customModelMode,
                                onClick = { customModelMode = true }
                            )
                        }

                        if (customModelMode) {
                            OutlinedTextField(
                                value = settings.model,
                                onValueChange = { v -> onUpdateSettings { it.copy(model = v) } },
                                label = { Text("Model", fontSize = 12.sp) },
                                singleLine = true,
                                textStyle = InkMarkMonoStyles.pageNumber,
                                shape = RoundedCornerShape(9.dp),
                                modifier = Modifier.fillMaxWidth()
                            )
                        }

                        OutlinedTextField(
                            value = settings.baseUrl,
                            onValueChange = { v -> onUpdateSettings { it.copy(baseUrl = v) } },
                            label = { Text("Base URL", fontSize = 12.sp) },
                            singleLine = true,
                            textStyle = InkMarkMonoStyles.pageNumber,
                            shape = RoundedCornerShape(9.dp),
                            modifier = Modifier.fillMaxWidth()
                        )

                        OutlinedTextField(
                            value = settings.apiKey,
                            onValueChange = { v -> onUpdateSettings { it.copy(apiKey = v) } },
                            label = { Text("API Key", fontSize = 12.sp) },
                            singleLine = true,
                            textStyle = InkMarkMonoStyles.pageNumber,
                            visualTransformation = if (showApiKey) VisualTransformation.None else PasswordVisualTransformation(),
                            trailingIcon = {
                                TextButton(onClick = { showApiKey = !showApiKey }) {
                                    Text(
                                        text = if (showApiKey) "隐藏" else "显示",
                                        fontSize = 12.sp,
                                        color = scheme.secondary
                                    )
                                }
                            },
                            shape = RoundedCornerShape(9.dp),
                            modifier = Modifier.fillMaxWidth()
                        )

                        // Test connection row
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            InkOutlinePillButton(
                                text = "测试",
                                icon = Icons.Rounded.Link,
                                height = 34.dp,
                                enabled = connectionTest !is ConnectionTestState.Testing,
                                onClick = onTestConnection
                            )

                            when (connectionTest) {
                                ConnectionTestState.Idle -> {}
                                ConnectionTestState.Testing -> InkSpinningArc(
                                    size = 16.dp,
                                    color = scheme.secondary
                                )
                                is ConnectionTestState.Success -> InkPillBadge(
                                    text = "${connectionTest.latencyMs}ms",
                                    tone = PillTone.OK,
                                    leadingIcon = Icons.Rounded.Check,
                                    isMono = true
                                )
                                is ConnectionTestState.Failure -> InkPillBadge(
                                    text = connectionTest.message.take(18),
                                    tone = PillTone.ERROR,
                                    isMono = true
                                )
                            }
                        }
                    }
                }
            }

            // Params Card
            InkCard {
                Column(
                    modifier = Modifier.padding(15.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(7.dp)
                    ) {
                        Icon(
                            imageVector = Icons.Rounded.Tune,
                            contentDescription = null,
                            tint = scheme.secondary,
                            modifier = Modifier.size(16.dp)
                        )
                        Text(
                            text = "参数",
                            fontSize = 14.5.sp,
                            fontWeight = FontWeight.Bold,
                            color = scheme.onSurface
                        )
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        OutlinedTextField(
                            value = settings.tocRange,
                            onValueChange = { v -> onUpdateSettings { it.copy(tocRange = v) } },
                            label = { Text("目录页", fontSize = 12.sp) },
                            placeholder = { Text("自动", fontSize = 12.sp) },
                            singleLine = true,
                            textStyle = InkMarkMonoStyles.pageNumber,
                            shape = RoundedCornerShape(9.dp),
                            modifier = Modifier.weight(1f)
                        )

                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            Text(
                                text = "偏移",
                                fontSize = 11.5.sp,
                                fontWeight = FontWeight.SemiBold,
                                color = scheme.onSurfaceVariant
                            )
                            Surface(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(48.dp),
                                shape = RoundedCornerShape(9.dp),
                                color = scheme.background,
                                border = BorderStroke(1.dp, ext.border)
                            ) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxSize()
                                        .padding(horizontal = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween
                                ) {
                                    Text(
                                        text = "−",
                                        fontSize = 17.sp,
                                        fontWeight = FontWeight.Bold,
                                        color = scheme.onSurfaceVariant,
                                        modifier = Modifier
                                            .clickable {
                                                onUpdateSettings { it.copy(defaultOffset = it.defaultOffset - 1) }
                                            }
                                            .padding(horizontal = 8.dp, vertical = 4.dp)
                                    )
                                    Text(
                                        text = OutlineLogic.formatOffset(settings.defaultOffset),
                                        style = InkMarkMonoStyles.offsetValue,
                                        color = scheme.onSurface
                                    )
                                    Text(
                                        text = "+",
                                        fontSize = 17.sp,
                                        fontWeight = FontWeight.Bold,
                                        color = scheme.onSurfaceVariant,
                                        modifier = Modifier
                                            .clickable {
                                                onUpdateSettings { it.copy(defaultOffset = it.defaultOffset + 1) }
                                            }
                                            .padding(horizontal = 8.dp, vertical = 4.dp)
                                    )
                                }
                            }
                        }
                    }

                    SettingsCheckRow(
                        label = "跳过已有目录",
                        checked = settings.skipExisting,
                        onCheckedChange = { v -> onUpdateSettings { it.copy(skipExisting = v) } }
                    )
                    HorizontalDivider(thickness = 1.dp, color = ext.border)
                    SettingsCheckRow(
                        label = "仅 Wi-Fi",
                        checked = settings.wifiOnly,
                        onCheckedChange = { v -> onUpdateSettings { it.copy(wifiOnly = v) } }
                    )
                    HorizontalDivider(thickness = 1.dp, color = ext.border)
                    SettingsCheckRow(
                        label = "写页码标签",
                        checked = settings.writePageLabels,
                        onCheckedChange = { v -> onUpdateSettings { it.copy(writePageLabels = v) } }
                    )
                    HorizontalDivider(thickness = 1.dp, color = ext.border)
                    SettingsCheckRow(
                        label = "深色模式",
                        checked = settings.darkMode,
                        onCheckedChange = { v -> onUpdateSettings { it.copy(darkMode = v) } }
                    )
                }
            }

            // Native engine status card
            InkCard(lowSurface = true) {
                Column(modifier = Modifier.padding(horizontal = 15.dp, vertical = 12.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            Text(
                                text = "内核",
                                fontSize = 13.5.sp,
                                fontWeight = FontWeight.Bold,
                                color = scheme.onSurface
                            )
                            Text(
                                text = "Rust JNI",
                                style = InkMarkMonoStyles.pageNumber,
                                color = scheme.onSurfaceVariant
                            )
                        }
                        InkPillBadge(
                            text = if (isNativeLoaded) "就绪" else "预览模式",
                            tone = if (isNativeLoaded) PillTone.OK else PillTone.NEUTRAL
                        )
                    }
                    HorizontalDivider(
                        thickness = 1.dp,
                        color = ext.border,
                        modifier = Modifier.padding(vertical = 8.dp)
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp)
                        ) {
                            Text(
                                text = "渲染",
                                fontSize = 13.5.sp,
                                fontWeight = FontWeight.Bold,
                                color = scheme.onSurface
                            )
                            Text(
                                text = "PdfRenderer",
                                style = InkMarkMonoStyles.pageNumber,
                                color = scheme.onSurfaceVariant
                            )
                        }
                        InkPillBadge(text = "就绪", tone = PillTone.OK)
                    }
                }
            }
        }
    }
}

@Composable
private fun SettingsCheckRow(
    label: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clickable { onCheckedChange(!checked) }
            .padding(vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween
    ) {
        Text(
            text = label,
            fontSize = 13.5.sp,
            color = MaterialTheme.colorScheme.onSurface
        )
        Checkbox(
            checked = checked,
            onCheckedChange = onCheckedChange,
            colors = CheckboxDefaults.colors(
                checkedColor = MaterialTheme.colorScheme.secondary
            )
        )
    }
}
