package com.inkmark.pdf.ui.theme

import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.ReadOnlyComposable

@Composable
fun InkMarkPdfTheme(
    darkTheme: Boolean = false,
    content: @Composable () -> Unit
) {
    val colorScheme = if (darkTheme) InkMarkDarkColorScheme else InkMarkLightColorScheme
    val extendedColors = if (darkTheme) DarkExtendedColors else LightExtendedColors

    CompositionLocalProvider(LocalInkMarkColors provides extendedColors) {
        MaterialTheme(
            colorScheme = colorScheme,
            typography = InkMarkTypography,
            shapes = InkMarkShapes,
            content = content
        )
    }
}

object InkMarkTheme {
    val extended: InkMarkExtendedColors
        @Composable
        @ReadOnlyComposable
        get() = LocalInkMarkColors.current
}
