package com.inkmark.pdf.ui.theme

import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

// InkMark PDF Core Palette
val InkBgLight = Color(0xFFFAF9FE)
val InkCardLight = Color(0xFFFFFFFF)
val InkSurfaceLowLight = Color(0xFFF4F3F8)
val InkSurfaceMedLight = Color(0xFFEEEDF4)
val InkSurfaceHighLight = Color(0xFFE7E6EF)

val InkPrimarySky = Color(0xFFA5D1FF)
val InkPrimaryNavy = Color(0xFF0B2545)
val InkPrimaryContainerLight = Color(0xFFD6EAFF)
val InkSecondaryBlue = Color(0xFF2D5B8F)
val InkSecondaryContainerLight = Color(0xFFDCE8FA)

val InkAmberContainerLight = Color(0xFFFFF0DB)
val InkOnAmberLight = Color(0xFF452B00)
val InkAmberBorderLight = Color(0xFFEBD0AC)

val InkSuccessLight = Color(0xFF15803D)
val InkSuccessContainerLight = Color(0xFFDCFCE7)
val InkOnSuccessContainerLight = Color(0xFF115229)

val InkErrorLight = Color(0xFFBA1A1A)
val InkErrorContainerLight = Color(0xFFFFDAD6)
val InkOnErrorContainerLight = Color(0xFF410002)

val InkBorderLight = Color(0xFFE1E3EA)
val InkOutlineLight = Color(0xFF7A7E88)
val InkTextPrimaryLight = Color(0xFF181A1E)
val InkTextSecondaryLight = Color(0xFF5A606B)

// Dark Mode Palette
val InkBgDark = Color(0xFF0E131D)
val InkCardDark = Color(0xFF161D2B)
val InkSurfaceLowDark = Color(0xFF1B2333)
val InkSurfaceMedDark = Color(0xFF222B3D)
val InkSurfaceHighDark = Color(0xFF2A354A)

val InkPrimaryContainerDark = Color(0xFF183B66)
val InkSecondaryDark = Color(0xFF8ABAF0)
val InkSecondaryContainerDark = Color(0xFF1C3554)

val InkAmberContainerDark = Color(0xFF3A280F)
val InkOnAmberDark = Color(0xFFFFE0B5)
val InkAmberBorderDark = Color(0xFF6B4B1F)

val InkSuccessDark = Color(0xFF4ADE80)
val InkSuccessContainerDark = Color(0xFF143522)
val InkOnSuccessContainerDark = Color(0xFFDCFCE7)

val InkErrorDark = Color(0xFFFFB4AB)
val InkErrorContainerDark = Color(0xFF690005)
val InkOnErrorContainerDark = Color(0xFFFFDAD6)

val InkBorderDark = Color(0xFF364154)
val InkOutlineDark = Color(0xFF8A93A5)
val InkTextPrimaryDark = Color(0xFFEDF1F8)
val InkTextSecondaryDark = Color(0xFFA2ACC0)

val InkMarkLightColorScheme = lightColorScheme(
    primary = InkPrimaryNavy,
    onPrimary = Color.White,
    primaryContainer = InkPrimaryContainerLight,
    onPrimaryContainer = InkPrimaryNavy,
    inversePrimary = InkPrimarySky,
    secondary = InkSecondaryBlue,
    onSecondary = Color.White,
    secondaryContainer = InkSecondaryContainerLight,
    onSecondaryContainer = InkPrimaryNavy,
    tertiary = InkSecondaryBlue,
    onTertiary = Color.White,
    tertiaryContainer = InkAmberContainerLight,
    onTertiaryContainer = InkOnAmberLight,
    background = InkBgLight,
    onBackground = InkTextPrimaryLight,
    surface = InkBgLight,
    onSurface = InkTextPrimaryLight,
    surfaceVariant = InkSurfaceLowLight,
    onSurfaceVariant = InkTextSecondaryLight,
    surfaceContainerLowest = InkCardLight,
    surfaceContainerLow = InkSurfaceLowLight,
    surfaceContainer = InkSurfaceMedLight,
    surfaceContainerHigh = InkSurfaceHighLight,
    surfaceContainerHighest = Color(0xFFDFDEE8),
    outline = InkOutlineLight,
    outlineVariant = InkBorderLight,
    error = InkErrorLight,
    onError = Color.White,
    errorContainer = InkErrorContainerLight,
    onErrorContainer = InkOnErrorContainerLight
)

val InkMarkDarkColorScheme = darkColorScheme(
    primary = InkPrimarySky,
    onPrimary = InkPrimaryNavy,
    primaryContainer = InkPrimaryContainerDark,
    onPrimaryContainer = InkPrimaryContainerLight,
    inversePrimary = InkPrimaryNavy,
    secondary = InkSecondaryDark,
    onSecondary = InkPrimaryNavy,
    secondaryContainer = InkSecondaryContainerDark,
    onSecondaryContainer = InkPrimaryContainerLight,
    tertiary = InkPrimarySky,
    onTertiary = InkPrimaryNavy,
    tertiaryContainer = InkAmberContainerDark,
    onTertiaryContainer = InkOnAmberDark,
    background = InkBgDark,
    onBackground = InkTextPrimaryDark,
    surface = InkBgDark,
    onSurface = InkTextPrimaryDark,
    surfaceVariant = InkSurfaceLowDark,
    onSurfaceVariant = InkTextSecondaryDark,
    surfaceContainerLowest = InkCardDark,
    surfaceContainerLow = InkSurfaceLowDark,
    surfaceContainer = InkSurfaceMedDark,
    surfaceContainerHigh = InkSurfaceHighDark,
    surfaceContainerHighest = Color(0xFF334059),
    outline = InkOutlineDark,
    outlineVariant = InkBorderDark,
    error = InkErrorDark,
    onError = InkOnErrorContainerLight,
    errorContainer = InkErrorContainerDark,
    onErrorContainer = InkOnErrorContainerDark
)

@Immutable
data class InkMarkExtendedColors(
    val cardSurface: Color,
    val lowSurface: Color,
    val border: Color,
    val accentSky: Color,
    val inkNavy: Color,
    val amberContainer: Color,
    val onAmberContainer: Color,
    val amberBorder: Color,
    val success: Color,
    val successContainer: Color,
    val onSuccessContainer: Color,
    val engineLlm: Color,
    val engineRule: Color,
    val engineOcr: Color,
    val paperSheet: Color,
    val paperInk: Color,
    val paperMuted: Color
)

val LightExtendedColors = InkMarkExtendedColors(
    cardSurface = InkCardLight,
    lowSurface = InkSurfaceLowLight,
    border = InkBorderLight,
    accentSky = InkPrimarySky,
    inkNavy = InkPrimaryNavy,
    amberContainer = InkAmberContainerLight,
    onAmberContainer = InkOnAmberLight,
    amberBorder = InkAmberBorderLight,
    success = InkSuccessLight,
    successContainer = InkSuccessContainerLight,
    onSuccessContainer = InkOnSuccessContainerLight,
    engineLlm = Color(0xFF2D5B8F),
    engineRule = Color(0xFF15803D),
    engineOcr = Color(0xFFD97706),
    paperSheet = Color(0xFFFFFEFA),
    paperInk = Color(0xFF1E2430),
    paperMuted = Color(0xFF6B7280)
)

val DarkExtendedColors = InkMarkExtendedColors(
    cardSurface = InkCardDark,
    lowSurface = InkSurfaceLowDark,
    border = InkBorderDark,
    accentSky = InkPrimarySky,
    inkNavy = InkPrimaryNavy,
    amberContainer = InkAmberContainerDark,
    onAmberContainer = InkOnAmberDark,
    amberBorder = InkAmberBorderDark,
    success = InkSuccessDark,
    successContainer = InkSuccessContainerDark,
    onSuccessContainer = InkOnSuccessContainerDark,
    engineLlm = Color(0xFF7CB6F7),
    engineRule = Color(0xFF4ADE80),
    engineOcr = Color(0xFFFBBF24),
    paperSheet = Color(0xFF1D2433),
    paperInk = Color(0xFFE7ECF5),
    paperMuted = Color(0xFF94A3B8)
)

val LocalInkMarkColors = staticCompositionLocalOf { LightExtendedColors }
