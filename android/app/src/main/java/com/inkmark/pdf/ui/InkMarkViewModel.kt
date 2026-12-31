package com.inkmark.pdf.ui

import android.app.Application
import android.graphics.Bitmap
import android.net.Uri
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.inkmark.pdf.engine.PdfRepository
import com.inkmark.pdf.model.AppDestination
import com.inkmark.pdf.model.AppSettings
import com.inkmark.pdf.model.AppTab
import com.inkmark.pdf.model.AuditSummary
import com.inkmark.pdf.model.BatchItem
import com.inkmark.pdf.model.BatchItemStatus
import com.inkmark.pdf.model.CompareViewMode
import com.inkmark.pdf.model.ConnectionTestState
import com.inkmark.pdf.model.DocumentSession
import com.inkmark.pdf.model.LlmStrategy
import com.inkmark.pdf.model.ModelPreset
import com.inkmark.pdf.model.OutlineLogic
import com.inkmark.pdf.model.RecentItem
import com.inkmark.pdf.model.RecognitionState
import com.inkmark.pdf.model.RecognitionStep
import com.inkmark.pdf.model.SplitChapterItem
import com.inkmark.pdf.model.SplitSummary
import com.inkmark.pdf.model.StepStatus
import com.inkmark.pdf.model.TocItem
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

data class PendingExport(
    val sourcePath: String,
    val suggestedFileName: String
)

data class InkMarkUiState(
    val activeTab: AppTab = AppTab.IMPORT,
    val destination: AppDestination = AppDestination.MAIN,
    val isNativeEngineLoaded: Boolean = false,
    val settings: AppSettings = AppSettings(),
    val connectionTest: ConnectionTestState = ConnectionTestState.Idle,
    val session: DocumentSession? = null,
    val previewBitmap: Bitmap? = null,
    val isRenderingPage: Boolean = false,
    val compareViewMode: CompareViewMode = CompareViewMode.SPLIT,
    val isEditMode: Boolean = false,
    val searchQuery: String = "",
    val showSearchBar: Boolean = false,
    val recognition: RecognitionState = RecognitionState(),
    val recentItems: List<RecentItem> = emptyList(),
    val batchItems: List<BatchItem> = emptyList(),
    val batchRunning: Boolean = false,
    val batchElapsedMs: Long = 0L,
    val batchTabStats: Boolean = false,
    val auditSummary: AuditSummary? = null,
    val auditBusy: Boolean = false,
    val splitLevel: Int = 1,
    val splitSummary: SplitSummary? = null,
    val splitBusy: Boolean = false,
    val splitError: String? = null,
    val pendingExport: PendingExport? = null,
    val toastMessage: String? = null
) {
    val batchCompletedCount: Int
        get() = batchItems.count {
            it.status == BatchItemStatus.DONE || it.status == BatchItemStatus.SKIPPED
        }

    val batchSuccessCount: Int
        get() = batchItems.count { it.status == BatchItemStatus.DONE }

    val batchTotalBookmarks: Int
        get() = batchItems.sumOf { it.entryCount }

    val batchOverallProgress: Float
        get() {
            if (batchItems.isEmpty()) return 0f
            val sum = batchItems.sumOf {
                when (it.status) {
                    BatchItemStatus.DONE, BatchItemStatus.SKIPPED, BatchItemStatus.ERROR -> 1.0
                    BatchItemStatus.RUNNING -> it.progress.toDouble().coerceIn(0.05, 0.99)
                    BatchItemStatus.QUEUED -> 0.0
                }
            }
            return (sum / batchItems.size).toFloat().coerceIn(0f, 1f)
        }
}

class InkMarkViewModel(application: Application) : AndroidViewModel(application) {
    private val repo = PdfRepository(application.applicationContext)

    private val _uiState = MutableStateFlow(
        InkMarkUiState(
            isNativeEngineLoaded = repo.isNativeEngineAvailable,
            settings = repo.loadSettings()
        )
    )
    val uiState: StateFlow<InkMarkUiState> = _uiState.asStateFlow()

    private var recognizeJob: Job? = null
    private var batchJob: Job? = null
    private var renderJob: Job? = null

    fun selectTab(tab: AppTab) {
        _uiState.update { it.copy(activeTab = tab, destination = AppDestination.MAIN) }
    }

    fun openDestination(destination: AppDestination) {
        _uiState.update { it.copy(destination = destination) }
    }

    fun backToMain() {
        _uiState.update { it.copy(destination = AppDestination.MAIN) }
    }

    fun consumeToast() {
        _uiState.update { it.copy(toastMessage = null) }
    }

    fun consumePendingExport() {
        _uiState.update { it.copy(pendingExport = null) }
    }

    // -------------------------------------------------------------------------
    // Single PDF Import & Recognition
    // -------------------------------------------------------------------------

    fun importSinglePdf(uri: Uri) {
        recognizeJob?.cancel()
        recognizeJob = viewModelScope.launch {
            val cachedRes = repo.importUriToCache(uri)
            if (cachedRes.isFailure) {
                showToast(cachedRes.exceptionOrNull()?.message ?: "导入失败")
                return@launch
            }
            val cached = cachedRes.getOrThrow()
            val settings = _uiState.value.settings
            val modelTag = if (settings.llmEnabled) settings.model else "离线规则"

            _uiState.update {
                it.copy(
                    recognition = RecognitionState(
                        active = true,
                        fileName = cached.displayName,
                        modelTag = modelTag,
                        progress = 0.14f,
                        steps = listOf(
                            RecognitionStep(1, "目录页", StepStatus.RUNNING, "扫描中"),
                            RecognitionStep(2, "解析", StepStatus.PENDING, "—"),
                            RecognitionStep(3, "偏移", StepStatus.PENDING, "—")
                        ),
                        previewNodes = emptyList(),
                        error = null
                    )
                )
            }

            // Animate step 1 -> 2 while native/local engine executes
            val animJob = launch {
                delay(240)
                _uiState.update { state ->
                    if (!state.recognition.active) state else state.copy(
                        recognition = state.recognition.copy(
                            progress = 0.42f,
                            steps = listOf(
                                RecognitionStep(1, "目录页", StepStatus.DONE, "已定位"),
                                RecognitionStep(2, "解析", StepStatus.RUNNING, "提取中"),
                                RecognitionStep(3, "偏移", StepStatus.PENDING, "—")
                            )
                        )
                    )
                }
                delay(280)
                _uiState.update { state ->
                    if (!state.recognition.active) state else state.copy(
                        recognition = state.recognition.copy(
                            progress = 0.72f,
                            steps = listOf(
                                RecognitionStep(1, "目录页", StepStatus.DONE, "已定位"),
                                RecognitionStep(2, "解析", StepStatus.DONE, "校验中"),
                                RecognitionStep(3, "偏移", StepStatus.RUNNING, "校准中")
                            )
                        )
                    )
                }
            }

            val autoRes = repo.runAuto(
                localPath = cached.localPath,
                displayName = cached.displayName,
                settings = settings,
                dryRun = true,
                writeOutput = false
            )
            animJob.cancel()

            if (autoRes.isFailure) {
                val err = autoRes.exceptionOrNull()?.message ?: "识别失败"
                val existing = repo.inspectAndReadOutline(cached.localPath).getOrNull()
                val total = (existing?.first ?: cached.totalPages).coerceAtLeast(1)
                val existingNodes = existing?.second.orEmpty()
                val session = DocumentSession(
                    uriString = cached.uriString,
                    localPath = cached.localPath,
                    displayName = cached.displayName,
                    totalPages = total,
                    fileSizeBytes = cached.fileSizeBytes,
                    nodes = existingNodes,
                    currentPreviewPage = 1
                )
                _uiState.update {
                    it.copy(
                        session = session,
                        recognition = it.recognition.copy(
                            progress = 1f,
                            error = err,
                            steps = listOf(
                                RecognitionStep(1, "目录页", StepStatus.DONE, "完成"),
                                RecognitionStep(2, "解析", StepStatus.DONE, "${existingNodes.size} 条"),
                                RecognitionStep(3, "偏移", StepStatus.DONE, "手动")
                            )
                        )
                    )
                }
                upsertRecent(
                    RecentItem(
                        id = cached.localPath,
                        name = cached.displayName,
                        uriString = cached.uriString,
                        localPath = cached.localPath,
                        badge = "待写 ${existingNodes.size}"
                    )
                )
                renderPage(cached.localPath, 1)
                return@launch
            }

            val auto = autoRes.getOrThrow()
            val tocLabel = auto.tocPages?.let { (s, e) -> "P.$s-$e" } ?: "自动"
            val session = DocumentSession(
                uriString = cached.uriString,
                localPath = cached.localPath,
                displayName = cached.displayName,
                totalPages = auto.totalPages,
                fileSizeBytes = cached.fileSizeBytes,
                isScanned = auto.isScanned,
                offset = auto.offset,
                tocPages = auto.tocPages,
                nodes = auto.nodes,
                currentPreviewPage = auto.nodes.firstOrNull()?.pdfPage?.coerceIn(1, auto.totalPages) ?: 1,
                romanStartPage = auto.romanStartPage
            )
            _uiState.update {
                it.copy(
                    session = session,
                    recognition = it.recognition.copy(
                        active = true,
                        progress = 1f,
                        steps = listOf(
                            RecognitionStep(1, "目录页", StepStatus.DONE, tocLabel),
                            RecognitionStep(2, "解析", StepStatus.DONE, "${auto.nodes.size} 条"),
                            RecognitionStep(3, "偏移", StepStatus.DONE, OutlineLogic.formatOffset(auto.offset))
                        ),
                        previewNodes = auto.nodes.take(3),
                        error = null
                    )
                )
            }
            upsertRecent(
                RecentItem(
                    id = cached.localPath,
                    name = cached.displayName,
                    uriString = cached.uriString,
                    localPath = cached.localPath,
                    badge = "待写 ${auto.nodes.size}",
                    isDone = false
                )
            )
            renderPage(session.localPath, session.currentPreviewPage)
            auto.note?.let { showToast(it) }
            delay(450)
            if (_uiState.value.recognition.active) {
                openCompareFromRecognition()
            }
        }
    }

    fun reRecognizeCurrent() {
        val current = _uiState.value.session ?: return
        importSinglePdf(Uri.parse(current.uriString))
    }

    fun cancelRecognition() {
        recognizeJob?.cancel()
        _uiState.update { it.copy(recognition = RecognitionState(active = false)) }
    }

    fun openCompareFromRecognition() {
        _uiState.update {
            it.copy(
                recognition = RecognitionState(active = false),
                activeTab = AppTab.COMPARE,
                destination = AppDestination.MAIN
            )
        }
        val session = _uiState.value.session
        if (session != null) {
            renderPage(session.localPath, session.currentPreviewPage)
        }
    }

    fun openRecentItem(item: RecentItem) {
        if (item.isBatch) {
            selectTab(AppTab.BATCH)
            return
        }
        val current = _uiState.value.session
        if (current != null && current.localPath == item.localPath) {
            selectTab(AppTab.COMPARE)
            renderPage(current.localPath, current.currentPreviewPage)
            return
        }
        viewModelScope.launch {
            val info = repo.inspectAndReadOutline(item.localPath).getOrNull()
            val total = (info?.first ?: 1).coerceAtLeast(1)
            val nodes = info?.second.orEmpty()
            val session = DocumentSession(
                uriString = item.uriString,
                localPath = item.localPath,
                displayName = item.name,
                totalPages = total,
                nodes = nodes,
                currentPreviewPage = nodes.firstOrNull()?.pdfPage?.coerceIn(1, total) ?: 1,
                savedWritten = item.isDone
            )
            _uiState.update {
                it.copy(
                    session = session,
                    activeTab = AppTab.COMPARE,
                    destination = AppDestination.MAIN
                )
            }
            renderPage(session.localPath, session.currentPreviewPage)
        }
    }

    // -------------------------------------------------------------------------
    // Compare, Preview & Outline Editing
    // -------------------------------------------------------------------------

    fun setCompareViewMode(mode: CompareViewMode) {
        _uiState.update { it.copy(compareViewMode = mode) }
    }

    fun toggleEditMode() {
        _uiState.update { it.copy(isEditMode = !it.isEditMode) }
    }

    fun toggleSearchBar() {
        _uiState.update {
            val next = !it.showSearchBar
            it.copy(showSearchBar = next, searchQuery = if (next) it.searchQuery else "")
        }
    }

    fun updateSearchQuery(q: String) {
        _uiState.update { it.copy(searchQuery = q) }
    }

    fun jumpToPage(page1Based: Int) {
        val session = _uiState.value.session ?: return
        val clamped = page1Based.coerceIn(1, session.totalPages.coerceAtLeast(1))
        if (clamped == session.currentPreviewPage && _uiState.value.previewBitmap != null) return
        _uiState.update { it.copy(session = session.copy(currentPreviewPage = clamped)) }
        renderPage(session.localPath, clamped)
    }

    fun stepPreviewPage(delta: Int) {
        val session = _uiState.value.session ?: return
        jumpToPage(session.currentPreviewPage + delta)
    }

    fun adjustOffset(delta: Int) {
        val session = _uiState.value.session ?: return
        val nextOffset = (session.offset + delta).coerceIn(-500, 500)
        val recomputed = OutlineLogic.recomputeNodes(session.nodes, nextOffset, session.totalPages)
        val targetPage = recomputed.firstOrNull()?.pdfPage?.coerceIn(1, session.totalPages)
            ?: session.currentPreviewPage
        _uiState.update {
            it.copy(
                session = session.copy(
                    offset = nextOffset,
                    nodes = recomputed,
                    currentPreviewPage = targetPage,
                    savedWritten = false
                )
            )
        }
        renderPage(session.localPath, targetPage)
    }

    fun jumpToFirstAnomaly() {
        val session = _uiState.value.session ?: return
        val bad = session.nodes.firstOrNull { it.hasIssue } ?: return
        jumpToPage(bad.pdfPage.coerceIn(1, session.totalPages))
        showToast("已定位: ${bad.title}")
    }

    fun addTocNode(title: String, level: Int, pdfPage: Int) {
        val session = _uiState.value.session ?: return
        val cleanTitle = title.trim().ifBlank { "新章节" }
        val clampedPage = pdfPage.coerceIn(1, session.totalPages.coerceAtLeast(1))
        val newItem = TocItem(
            id = repo.nextId(),
            level = level.coerceIn(1, 3),
            title = cleanTitle,
            bookPage = clampedPage - session.offset,
            pdfPage = clampedPage,
            pdfEnd = clampedPage
        )
        val updated = OutlineLogic.recomputeNodes(
            session.nodes + newItem,
            session.offset,
            session.totalPages
        )
        _uiState.update {
            it.copy(session = session.copy(nodes = updated, savedWritten = false))
        }
    }

    fun updateTocNode(id: Long, title: String, level: Int, pdfPage: Int) {
        val session = _uiState.value.session ?: return
        val cleanTitle = title.trim().ifBlank { "未命名" }
        val clampedPage = pdfPage.coerceIn(1, session.totalPages.coerceAtLeast(1))
        val updatedList = session.nodes.map { node ->
            if (node.id == id) {
                node.copy(
                    title = cleanTitle,
                    level = level.coerceIn(1, 3),
                    bookPage = clampedPage - session.offset,
                    pdfPage = clampedPage
                )
            } else {
                node
            }
        }
        val recomputed = OutlineLogic.recomputeNodes(updatedList, session.offset, session.totalPages)
        _uiState.update {
            it.copy(session = session.copy(nodes = recomputed, savedWritten = false))
        }
    }

    fun cycleNodeLevel(id: Long) {
        val session = _uiState.value.session ?: return
        val updatedList = session.nodes.map { node ->
            if (node.id == id) node.copy(level = (node.level % 3) + 1) else node
        }
        _uiState.update {
            it.copy(session = session.copy(nodes = updatedList, savedWritten = false))
        }
    }

    fun deleteTocNode(id: Long) {
        val session = _uiState.value.session ?: return
        val updated = OutlineLogic.recomputeNodes(
            session.nodes.filterNot { it.id == id },
            session.offset,
            session.totalPages
        )
        _uiState.update {
            it.copy(session = session.copy(nodes = updated, savedWritten = false))
        }
    }

    fun moveTocNode(id: Long, direction: Int) {
        val session = _uiState.value.session ?: return
        val list = session.nodes.toMutableList()
        val idx = list.indexOfFirst { it.id == id }
        val target = idx + direction
        if (idx < 0 || target !in list.indices) return
        val item = list.removeAt(idx)
        list.add(target, item)
        val recomputed = OutlineLogic.recomputeNodes(list, session.offset, session.totalPages)
        _uiState.update {
            it.copy(session = session.copy(nodes = recomputed, savedWritten = false))
        }
    }

    fun saveOutlineLocally(triggerExportAfter: Boolean = false) {
        val session = _uiState.value.session ?: return
        if (!repo.isNativeEngineAvailable) {
            showToast("当前为预览模式（未加载 Rust 原生引擎），无法写入书签")
            return
        }
        if (session.nodes.isEmpty()) {
            showToast("目录为空")
            return
        }
        viewModelScope.launch {
            val res = repo.writeNodesToCacheOutput(
                localPath = session.localPath,
                displayName = session.displayName,
                nodes = session.nodes,
                offset = session.offset,
                writePageLabels = _uiState.value.settings.writePageLabels,
                romanStartPage = session.romanStartPage
            )
            if (res.isSuccess) {
                val outPath = res.getOrThrow()
                val suggestedName = session.displayName.removeSuffix(".pdf") + "_目录.pdf"
                _uiState.update {
                    it.copy(
                        session = session.copy(savedWritten = true, writtenLocalPath = outPath),
                        pendingExport = if (triggerExportAfter) {
                            PendingExport(outPath, suggestedName)
                        } else {
                            it.pendingExport
                        }
                    )
                }
                upsertRecent(
                    RecentItem(
                        id = session.localPath,
                        name = session.displayName,
                        uriString = session.uriString,
                        localPath = outPath,
                        badge = "已写 ${session.nodes.size}",
                        isDone = true
                    )
                )
                if (!triggerExportAfter) {
                    showToast("已写入 ${session.nodes.size} 条")
                }
            } else {
                showToast(res.exceptionOrNull()?.message ?: "写入失败")
            }
        }
    }

    fun requestExportChapter(chapter: SplitChapterItem) {
        val name = "${chapter.index.toString().padStart(2, '0')}_${chapter.title}.pdf"
        _uiState.update {
            it.copy(pendingExport = PendingExport(chapter.path, name))
        }
    }

    fun completeExportToUri(targetUri: Uri) {
        val pending = _uiState.value.pendingExport ?: return
        _uiState.update { it.copy(pendingExport = null) }
        viewModelScope.launch {
            val res = repo.exportFileToUri(pending.sourcePath, targetUri)
            if (res.isSuccess) {
                showToast("已导出")
            } else {
                showToast(res.exceptionOrNull()?.message ?: "导出失败")
            }
        }
    }

    private fun renderPage(localPath: String, page1Based: Int) {
        renderJob?.cancel()
        renderJob = viewModelScope.launch {
            _uiState.update { it.copy(isRenderingPage = true) }
            val bmp = repo.renderPageBitmap(localPath, page1Based)
            _uiState.update { it.copy(previewBitmap = bmp, isRenderingPage = false) }
        }
    }

    // -------------------------------------------------------------------------
    // Batch Queue
    // -------------------------------------------------------------------------

    fun addBatchPdfs(uris: List<Uri>) {
        if (uris.isEmpty()) return
        viewModelScope.launch {
            val newItems = mutableListOf<BatchItem>()
            for (uri in uris) {
                val cached = repo.importUriToCache(uri).getOrNull() ?: continue
                if (_uiState.value.batchItems.none { it.localPath == cached.localPath }) {
                    newItems.add(
                        BatchItem(
                            id = cached.localPath,
                            uriString = cached.uriString,
                            localPath = cached.localPath,
                            name = cached.displayName
                        )
                    )
                }
            }
            if (newItems.isNotEmpty()) {
                _uiState.update {
                    it.copy(
                        batchItems = it.batchItems + newItems,
                        activeTab = AppTab.BATCH,
                        destination = AppDestination.MAIN
                    )
                }
                showToast("已加入 ${newItems.size} 本")
            }
        }
    }

    fun setBatchTabStats(showStats: Boolean) {
        _uiState.update { it.copy(batchTabStats = showStats) }
    }

    fun startBatch(retryFailedOnly: Boolean = false) {
        if (_uiState.value.batchRunning) return
        if (!repo.isNativeEngineAvailable) {
            showToast("当前为预览模式（未加载 Rust 原生引擎），已禁用批量写入")
            return
        }
        val targets = _uiState.value.batchItems.filter {
            if (retryFailedOnly) it.status == BatchItemStatus.ERROR
            else it.status == BatchItemStatus.QUEUED || it.status == BatchItemStatus.ERROR
        }
        if (targets.isEmpty()) {
            showToast("队列无待处理文件")
            return
        }
        val initialSettings = _uiState.value.settings
        if (initialSettings.effectiveLlmMode != "off" && initialSettings.wifiOnly && !repo.isWifiConnected()) {
            showToast("仅 Wi-Fi 模式：当前非 Wi-Fi，将跳过远程 LLM 仅本地识别")
        }

        batchJob?.cancel()
        batchJob = viewModelScope.launch {
            val startTime = System.currentTimeMillis()
            val settings = _uiState.value.settings
            _uiState.update { it.copy(batchRunning = true) }

            for (target in targets) {
                updateBatchItem(target.id) {
                    it.copy(
                        status = BatchItemStatus.RUNNING,
                        stageLabel = "目录探测",
                        progress = 0.24f,
                        error = null
                    )
                }

                // Skip check when enabled
                if (settings.skipExisting) {
                    val existing = repo.inspectAndReadOutline(target.localPath).getOrNull()
                    if (existing != null && existing.second.isNotEmpty()) {
                        updateBatchItem(target.id) {
                            it.copy(
                                status = BatchItemStatus.SKIPPED,
                                stageLabel = "已跳过",
                                progress = 1f,
                                entryCount = existing.second.size,
                                nodes = existing.second
                            )
                        }
                        _uiState.update { it.copy(batchElapsedMs = System.currentTimeMillis() - startTime) }
                        continue
                    }
                }

                val stageAnimator = launch {
                    delay(220)
                    updateBatchItem(target.id) {
                        if (it.status != BatchItemStatus.RUNNING) it
                        else it.copy(stageLabel = "偏移校准", progress = 0.64f)
                    }
                }

                val res = repo.runAuto(
                    localPath = target.localPath,
                    displayName = target.name,
                    settings = settings,
                    dryRun = false,
                    writeOutput = true,
                    force = false
                )
                stageAnimator.cancel()

                if (res.isSuccess) {
                    val auto = res.getOrThrow()
                    val writtenFileOk = auto.status == "written" &&
                        !auto.writtenPath.isNullOrBlank() &&
                        java.io.File(auto.writtenPath).isFile
                    if (writtenFileOk) {
                        updateBatchItem(target.id) {
                            it.copy(
                                status = BatchItemStatus.DONE,
                                stageLabel = "完成",
                                progress = 1f,
                                entryCount = auto.nodes.size,
                                offset = auto.offset,
                                engineTag = auto.engineTag,
                                outputPath = auto.writtenPath,
                                nodes = auto.nodes,
                                error = null
                            )
                        }
                    } else {
                        val reviewReason = when (auto.status) {
                            "aborted_low_confidence" -> "偏移置信度偏低，已拦截写入，请点开复核"
                            "aborted_out_of_range" -> "存在越界页码，已拦截写入，请点开复核"
                            else -> "未生成有效输出副本 (${auto.status})，请点开复核"
                        }
                        updateBatchItem(target.id) {
                            it.copy(
                                status = BatchItemStatus.ERROR,
                                stageLabel = "待复核",
                                progress = 1f,
                                entryCount = auto.nodes.size,
                                offset = auto.offset,
                                engineTag = auto.engineTag,
                                outputPath = null,
                                nodes = auto.nodes,
                                error = reviewReason
                            )
                        }
                    }
                } else {
                    updateBatchItem(target.id) {
                        it.copy(
                            status = BatchItemStatus.ERROR,
                            stageLabel = "异常",
                            progress = 1f,
                            error = res.exceptionOrNull()?.message ?: "识别异常"
                        )
                    }
                }
                _uiState.update { it.copy(batchElapsedMs = System.currentTimeMillis() - startTime) }
            }

            _uiState.update {
                it.copy(
                    batchRunning = false,
                    batchElapsedMs = System.currentTimeMillis() - startTime
                )
            }
            val doneCount = _uiState.value.batchCompletedCount
            val totalCount = _uiState.value.batchItems.size
            if (totalCount > 0) {
                upsertRecent(
                    RecentItem(
                        id = "batch_latest",
                        name = "批量队列 (${totalCount} 本)",
                        uriString = "",
                        localPath = "",
                        badge = "$doneCount/$totalCount",
                        isDone = doneCount == totalCount,
                        isBatch = true
                    )
                )
            }
        }
    }

    fun stopBatch() {
        batchJob?.cancel()
        _uiState.update { state ->
            state.copy(
                batchRunning = false,
                batchItems = state.batchItems.map { item ->
                    if (item.status == BatchItemStatus.RUNNING) {
                        item.copy(status = BatchItemStatus.QUEUED, stageLabel = "已暂停", progress = 0f)
                    } else {
                        item
                    }
                }
            )
        }
    }

    fun openBatchItemInCompare(item: BatchItem) {
        viewModelScope.launch {
            val total = repo.getPageCountWithRenderer(item.localPath).coerceAtLeast(1)
            val session = DocumentSession(
                uriString = item.uriString,
                localPath = item.localPath,
                displayName = item.name,
                totalPages = total,
                offset = item.offset,
                nodes = item.nodes,
                currentPreviewPage = item.nodes.firstOrNull()?.pdfPage?.coerceIn(1, total) ?: 1,
                savedWritten = item.status == BatchItemStatus.DONE,
                writtenLocalPath = item.outputPath
            )
            _uiState.update {
                it.copy(
                    session = session,
                    activeTab = AppTab.COMPARE,
                    destination = AppDestination.MAIN
                )
            }
            renderPage(session.localPath, session.currentPreviewPage)
        }
    }

    private fun updateBatchItem(id: String, transform: (BatchItem) -> BatchItem) {
        _uiState.update { state ->
            state.copy(
                batchItems = state.batchItems.map { item ->
                    if (item.id == id) transform(item) else item
                }
            )
        }
    }

    // -------------------------------------------------------------------------
    // Split & Audit Tools
    // -------------------------------------------------------------------------

    fun setSplitLevel(level: Int) {
        _uiState.update { it.copy(splitLevel = level.coerceIn(1, 3)) }
    }

    fun runAuditOnUri(uri: Uri) {
        viewModelScope.launch {
            _uiState.update { it.copy(auditBusy = true, destination = AppDestination.AUDIT) }
            val cached = repo.importUriToCache(uri).getOrNull()
            if (cached == null) {
                _uiState.update { it.copy(auditBusy = false) }
                showToast("读取失败")
                return@launch
            }
            runAuditOnLocal(cached.localPath, cached.displayName)
        }
    }

    fun runAuditOnCurrent() {
        val session = _uiState.value.session ?: return
        val written = session.writtenLocalPath?.takeIf { java.io.File(it).isFile }
        val targetPath = written ?: session.localPath
        val targetName = if (written != null) "${session.displayName} (已写入)" else session.displayName
        viewModelScope.launch {
            _uiState.update { it.copy(auditBusy = true) }
            runAuditOnLocal(targetPath, targetName)
        }
    }

    private suspend fun runAuditOnLocal(localPath: String, displayName: String) {
        val res = repo.auditPdf(localPath, displayName)
        _uiState.update {
            it.copy(
                auditBusy = false,
                auditSummary = res.getOrNull()
            )
        }
        if (res.isFailure) {
            showToast(res.exceptionOrNull()?.message ?: "体检失败")
        }
    }

    fun runSplitOnUri(uri: Uri) {
        viewModelScope.launch {
            _uiState.update { it.copy(splitBusy = true, splitError = null) }
            val cached = repo.importUriToCache(uri).getOrNull()
            if (cached == null) {
                _uiState.update { it.copy(splitBusy = false, splitError = "读取失败") }
                return@launch
            }
            runSplitOnLocal(cached.localPath, cached.displayName)
        }
    }

    fun runSplitOnCurrent() {
        val session = _uiState.value.session ?: return
        val written = session.writtenLocalPath?.takeIf { java.io.File(it).isFile }
        val targetPath = written ?: session.localPath
        val targetName = if (written != null) "${session.displayName} (已写入)" else session.displayName
        viewModelScope.launch {
            _uiState.update { it.copy(splitBusy = true, splitError = null) }
            runSplitOnLocal(targetPath, targetName)
        }
    }

    private suspend fun runSplitOnLocal(localPath: String, displayName: String) {
        val level = _uiState.value.splitLevel
        val res = repo.splitPdf(localPath, displayName, level)
        _uiState.update {
            it.copy(
                splitBusy = false,
                splitSummary = res.getOrNull(),
                splitError = res.exceptionOrNull()?.message
            )
        }
    }

    // -------------------------------------------------------------------------
    // Settings & Quick LLM Controls
    // -------------------------------------------------------------------------

    fun toggleLlmEnabled(enabled: Boolean) {
        updateSettingsAndSave { it.copy(llmEnabled = enabled) }
    }

    fun selectLlmStrategy(strategy: LlmStrategy) {
        updateSettingsAndSave { it.copy(llmEnabled = true, llmStrategy = strategy) }
    }

    fun applyModelPreset(preset: ModelPreset) {
        updateSettingsAndSave {
            it.copy(
                llmEnabled = true,
                provider = preset.provider,
                model = preset.model,
                baseUrl = preset.baseUrl
            )
        }
    }

    fun updateSettingsDraft(transform: (AppSettings) -> AppSettings) {
        _uiState.update { it.copy(settings = transform(it.settings)) }
    }

    fun saveSettings() {
        val current = _uiState.value.settings
        viewModelScope.launch {
            repo.saveSettings(current)
            showToast("设置已保存")
        }
    }

    fun testLlmConnection() {
        val current = _uiState.value.settings
        _uiState.update { it.copy(connectionTest = ConnectionTestState.Testing) }
        viewModelScope.launch {
            val res = repo.testLlmConnection(current)
            _uiState.update {
                it.copy(
                    connectionTest = if (res.isSuccess) {
                        val (ms, msg) = res.getOrThrow()
                        ConnectionTestState.Success(ms, msg)
                    } else {
                        ConnectionTestState.Failure(res.exceptionOrNull()?.message ?: "连接失败")
                    }
                )
            }
        }
    }

    private fun updateSettingsAndSave(transform: (AppSettings) -> AppSettings) {
        val updated = transform(_uiState.value.settings)
        _uiState.update { it.copy(settings = updated) }
        viewModelScope.launch { repo.saveSettings(updated) }
    }

    private fun upsertRecent(item: RecentItem) {
        _uiState.update { state ->
            val filtered = state.recentItems.filterNot { it.id == item.id }
            state.copy(recentItems = (listOf(item) + filtered).take(6))
        }
    }

    private fun showToast(message: String) {
        _uiState.update { it.copy(toastMessage = message) }
    }
}
