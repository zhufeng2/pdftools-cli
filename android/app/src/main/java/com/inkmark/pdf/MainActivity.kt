package com.inkmark.pdf

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Parcelable
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.viewModels
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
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
                    intent.getParcelableExtra<Parcelable>(Intent.EXTRA_STREAM) as? Uri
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

    val canNavigateBack = state.recognition.active ||
        state.destination != AppDestination.MAIN ||
        state.activeTab != AppTab.IMPORT

    BackHandler(enabled = canNavigateBack) {
        when {
            state.recognition.active -> viewModel.cancelRecognition()
            state.destination != AppDestination.MAIN -> viewModel.backToMain()
            state.activeTab != AppTab.IMPORT -> viewModel.selectTab(AppTab.IMPORT)
        }
    }

    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
            .statusBarsPadding()
            .navigationBarsPadding()
    ) {
        Scaffold(
            containerColor = MaterialTheme.colorScheme.background,
            snackbarHost = { SnackbarHost(hostState = snackbarHostState) }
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
                            activeSessionName = state.session?.displayName,
                            batchCount = state.batchItems.size,
                            onPickSinglePdf = { pickSingleLauncher.launch(pdfMime) },
                            onPickBatchPdfs = { pickBatchLauncher.launch(pdfMime) },
                            onOpenSettings = { viewModel.openDestination(AppDestination.SETTINGS) },
                            onOpenSplit = { viewModel.openDestination(AppDestination.SPLIT) },
                            onOpenAudit = { viewModel.openDestination(AppDestination.AUDIT) },
                            onResumeCompare = { viewModel.selectTab(AppTab.COMPARE) },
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
                            onBack = { viewModel.selectTab(AppTab.IMPORT) },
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
