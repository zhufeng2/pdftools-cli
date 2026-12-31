package com.inkmark.pdf

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.FormatListBulleted
import androidx.compose.material.icons.rounded.Bolt
import androidx.compose.material.icons.rounded.Upload
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.inkmark.pdf.model.AppDestination
import com.inkmark.pdf.model.AppTab
import com.inkmark.pdf.ui.InkMarkViewModel
import com.inkmark.pdf.ui.screens.AuditScreen
import com.inkmark.pdf.ui.screens.BatchScreen
import com.inkmark.pdf.ui.screens.CompareScreen
import com.inkmark.pdf.ui.screens.ImportScreen
import com.inkmark.pdf.ui.screens.RecognizingOverlay
import com.inkmark.pdf.ui.screens.SettingsScreen
import com.inkmark.pdf.ui.screens.SplitScreen
import com.inkmark.pdf.ui.theme.InkMarkPdfTheme
import com.inkmark.pdf.ui.theme.InkMarkTheme

class MainActivity : ComponentActivity() {
    private val viewModel: InkMarkViewModel by viewModels()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        handleIncomingIntent(intent)

        setContent {
            val state by viewModel.uiState.collectAsStateWithLifecycle()
            InkMarkPdfTheme(darkTheme = state.settings.darkMode) {
                InkMarkAppRoot(viewModel = viewModel)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        handleIncomingIntent(intent)
    }

    private fun handleIncomingIntent(intent: Intent?) {
        if (intent == null) return
        val uri: Uri? = when (intent.action) {
            Intent.ACTION_VIEW -> intent.data
            Intent.ACTION_SEND -> {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableExtra(Intent.EXTRA_STREAM)
                }
            }
            else -> null
        }
        if (uri != null) {
            viewModel.importSinglePdf(uri)
        }
    }
}

@Composable
private fun InkMarkAppRoot(viewModel: InkMarkViewModel) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snackbarHostState = remember { SnackbarHostState() }

    val pickSingleLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) viewModel.importSinglePdf(uri)
    }

    val pickBatchLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        if (uris.isNotEmpty()) viewModel.addBatchPdfs(uris)
    }

    val pickSplitLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) viewModel.runSplitOnUri(uri)
    }

    val pickAuditLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) viewModel.runAuditOnUri(uri)
    }

    val exportDocLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.CreateDocument("application/pdf")
    ) { uri ->
        if (uri != null) {
            viewModel.completeExportToUri(uri)
        } else {
            viewModel.consumePendingExport()
        }
    }

    LaunchedEffect(state.pendingExport) {
        val pending = state.pendingExport
        if (pending != null) {
            exportDocLauncher.launch(pending.suggestedFileName)
        }
    }

    LaunchedEffect(state.toastMessage) {
        val msg = state.toastMessage
        if (msg != null) {
            snackbarHostState.showSnackbar(msg)
            viewModel.consumeToast()
        }
    }

    val pdfMime = remember { arrayOf("application/pdf") }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .statusBarsPadding()
    ) {
        Scaffold(
            containerColor = MaterialTheme.colorScheme.background,
            snackbarHost = { SnackbarHost(hostState = snackbarHostState) },
            bottomBar = {
                if (state.destination == AppDestination.MAIN) {
                    InkBottomNavBar(
                        activeTab = state.activeTab,
                        onSelectTab = viewModel::selectTab
                    )
                }
            }
        ) { innerPadding ->
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding)
            ) {
                when (state.destination) {
                    AppDestination.SETTINGS -> SettingsScreen(
                        settings = state.settings,
                        isNativeLoaded = state.isNativeEngineLoaded,
                        connectionTest = state.connectionTest,
                        onBack = viewModel::backToMain,
                        onSave = viewModel::saveSettings,
                        onUpdateSettings = viewModel::updateSettingsDraft,
                        onApplyPreset = viewModel::applyModelPreset,
                        onTestConnection = viewModel::testLlmConnection
                    )

                    AppDestination.SPLIT -> SplitScreen(
                        activeSession = state.session,
                        level = state.splitLevel,
                        busy = state.splitBusy,
                        summary = state.splitSummary,
                        error = state.splitError,
                        onBack = viewModel::backToMain,
                        onSelectLevel = viewModel::setSplitLevel,
                        onPickPdfToSplit = { pickSplitLauncher.launch(pdfMime) },
                        onSplitCurrent = viewModel::runSplitOnCurrent,
                        onExportChapter = viewModel::requestExportChapter
                    )

                    AppDestination.AUDIT -> AuditScreen(
                        activeSession = state.session,
                        busy = state.auditBusy,
                        summary = state.auditSummary,
                        onBack = viewModel::backToMain,
                        onPickPdfToAudit = { pickAuditLauncher.launch(pdfMime) },
                        onAuditCurrent = viewModel::runAuditOnCurrent
                    )

                    AppDestination.MAIN -> when (state.activeTab) {
                        AppTab.IMPORT -> ImportScreen(
                            settings = state.settings,
                            recentItems = state.recentItems,
                            onPickSinglePdf = { pickSingleLauncher.launch(pdfMime) },
                            onPickBatchPdfs = { pickBatchLauncher.launch(pdfMime) },
                            onOpenSettings = { viewModel.openDestination(AppDestination.SETTINGS) },
                            onOpenSplit = { viewModel.openDestination(AppDestination.SPLIT) },
                            onOpenAudit = { viewModel.openDestination(AppDestination.AUDIT) },
                            onOpenBatchTab = { viewModel.selectTab(AppTab.BATCH) },
                            onToggleLlm = viewModel::toggleLlmEnabled,
                            onOpenRecent = viewModel::openRecentItem
                        )

                        AppTab.COMPARE -> CompareScreen(
                            session = state.session,
                            previewBitmap = state.previewBitmap,
                            isRenderingPage = state.isRenderingPage,
                            viewMode = state.compareViewMode,
                            isEditMode = state.isEditMode,
                            showSearchBar = state.showSearchBar,
                            searchQuery = state.searchQuery,
                            onBack = { viewModel.selectTab(AppTab.IMPORT) },
                            onOpenSettings = { viewModel.openDestination(AppDestination.SETTINGS) },
                            onPickSinglePdf = { pickSingleLauncher.launch(pdfMime) },
                            onSetViewMode = viewModel::setCompareViewMode,
                            onToggleSearch = viewModel::toggleSearchBar,
                            onSearchQueryChange = viewModel::updateSearchQuery,
                            onToggleEdit = viewModel::toggleEditMode,
                            onReRecognize = viewModel::reRecognizeCurrent,
                            onAdjustOffset = viewModel::adjustOffset,
                            onJumpFirstAnomaly = viewModel::jumpToFirstAnomaly,
                            onStepPage = viewModel::stepPreviewPage,
                            onJumpToPage = viewModel::jumpToPage,
                            onAddNode = viewModel::addTocNode,
                            onUpdateNode = viewModel::updateTocNode,
                            onCycleLevel = viewModel::cycleNodeLevel,
                            onDeleteNode = viewModel::deleteTocNode,
                            onMoveNode = viewModel::moveTocNode,
                            onSave = { viewModel.saveOutlineLocally(triggerExportAfter = false) },
                            onSaveAs = { viewModel.saveOutlineLocally(triggerExportAfter = true) }
                        )

                        AppTab.BATCH -> BatchScreen(
                            items = state.batchItems,
                            isRunning = state.batchRunning,
                            elapsedMs = state.batchElapsedMs,
                            overallProgress = state.batchOverallProgress,
                            completedCount = state.batchCompletedCount,
                            successCount = state.batchSuccessCount,
                            totalBookmarks = state.batchTotalBookmarks,
                            showStatsTab = state.batchTabStats,
                            onSetShowStats = viewModel::setBatchTabStats,
                            onAddFiles = { pickBatchLauncher.launch(pdfMime) },
                            onOpenSettings = { viewModel.openDestination(AppDestination.SETTINGS) },
                            onStart = { viewModel.startBatch(retryFailedOnly = false) },
                            onStop = viewModel::stopBatch,
                            onRetryFailed = { viewModel.startBatch(retryFailedOnly = true) },
                            onOpenItem = viewModel::openBatchItemInCompare
                        )
                    }
                }
            }
        }

        // Recognizing bottom sheet overlay
        RecognizingOverlay(
            state = state.recognition,
            onCancel = viewModel::cancelRecognition,
            onCompare = viewModel::openCompareFromRecognition
        )
    }
}

@Composable
private fun InkBottomNavBar(
    activeTab: AppTab,
    onSelectTab: (AppTab) -> Unit
) {
    val ext = InkMarkTheme.extended
    val scheme = MaterialTheme.colorScheme
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(ext.cardSurface)
            .navigationBarsPadding()
    ) {
        HorizontalDivider(thickness = 1.dp, color = ext.border)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .height(64.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.SpaceAround
        ) {
            AppTab.entries.forEach { tab ->
                val selected = tab == activeTab
                val icon = when (tab) {
                    AppTab.IMPORT -> Icons.Rounded.Upload
                    AppTab.COMPARE -> Icons.AutoMirrored.Rounded.FormatListBulleted
                    AppTab.BATCH -> Icons.Rounded.Bolt
                }
                Column(
                    modifier = Modifier
                        .clip(RoundedCornerShape(12.dp))
                        .clickable { onSelectTab(tab) }
                        .padding(horizontal = 12.dp, vertical = 4.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(3.dp)
                ) {
                    Box(
                        modifier = Modifier
                            .width(56.dp)
                            .height(30.dp)
                            .clip(RoundedCornerShape(999.dp))
                            .background(if (selected) scheme.secondaryContainer else Color.Transparent),
                        contentAlignment = Alignment.Center
                    ) {
                        Icon(
                            imageVector = icon,
                            contentDescription = tab.label,
                            tint = if (selected) scheme.onSecondaryContainer else scheme.onSurfaceVariant,
                            modifier = Modifier.size(19.dp)
                        )
                    }
                    Text(
                        text = tab.label,
                        fontSize = 11.sp,
                        fontWeight = FontWeight.SemiBold,
                        color = if (selected) scheme.onSecondaryContainer else scheme.onSurfaceVariant
                    )
                }
            }
        }
    }
}
