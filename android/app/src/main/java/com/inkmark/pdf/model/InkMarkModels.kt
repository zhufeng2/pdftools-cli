package com.inkmark.pdf.model

enum class AppTab(val label: String) {
    IMPORT("导入"),
    COMPARE("目录"),
    BATCH("批量")
}

enum class AppDestination {
    MAIN,
    SETTINGS,
    SPLIT,
    AUDIT
}

enum class LlmStrategy(val wireValue: String, val label: String) {
    POLISH_SCANNED("polish-scanned", "扫描"),
    POLISH("polish", "全量"),
    AUTO("auto", "自动");

    companion object {
        fun fromWire(raw: String?): LlmStrategy = when (raw?.trim()?.lowercase()) {
            "polish", "always" -> POLISH
            "auto" -> AUTO
            else -> POLISH_SCANNED
        }
    }
}

data class ModelPreset(
    val id: String,
    val label: String,
    val provider: String,
    val model: String,
    val baseUrl: String
)

val BUILTIN_MODEL_PRESETS = listOf(
    ModelPreset(
        id = "qwen3.8",
        label = "qwen3.8-flash",
        provider = "qwen",
        model = "qwen3.8-flash",
        baseUrl = "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
    ),
    ModelPreset(
        id = "qwen3.7",
        label = "qwen3.7-flash",
        provider = "qwen",
        model = "qwen3.7-flash",
        baseUrl = "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
    ),
    ModelPreset(
        id = "glm4",
        label = "glm-4-flash",
        provider = "glm",
        model = "glm-4-flash",
        baseUrl = "https://open.bigmodel.cn/api/paas/v4/chat/completions"
    ),
    ModelPreset(
        id = "gpt4o",
        label = "gpt-4o-mini",
        provider = "openai",
        model = "gpt-4o-mini",
        baseUrl = "https://api.openai.com/v1/chat/completions"
    )
)

data class TocItem(
    val id: Long,
    val level: Int,
    val title: String,
    val bookPage: Int?,
    val pdfPage: Int,
    val pdfEnd: Int = pdfPage,
    val isAbsolute: Boolean = false,
    val isRoman: Boolean = false,
    val romanLabel: String = "",
    val hasIssue: Boolean = false
)

enum class CompareViewMode(val label: String) {
    SPLIT("对比"),
    OUTLINE("目录"),
    PAGE("原页")
}

data class DocumentSession(
    val uriString: String,
    val localPath: String,
    val displayName: String,
    val totalPages: Int,
    val fileSizeBytes: Long = 0L,
    val isScanned: Boolean = false,
    val offset: Int = 0,
    val tocPages: Pair<Int, Int>? = null,
    val nodes: List<TocItem> = emptyList(),
    val currentPreviewPage: Int = 1,
    val savedWritten: Boolean = false,
    val writtenLocalPath: String? = null,
    val romanStartPage: Int? = null
) {
    val anomalyCount: Int
        get() = nodes.count { it.hasIssue }
}

data class RecentItem(
    val id: String,
    val name: String,
    val uriString: String,
    val localPath: String,
    val badge: String,
    val isDone: Boolean = false,
    val isBatch: Boolean = false
)

enum class StepStatus {
    PENDING,
    RUNNING,
    DONE
}

data class RecognitionStep(
    val index: Int,
    val label: String,
    val status: StepStatus,
    val detail: String
)

data class RecognitionState(
    val active: Boolean = false,
    val fileName: String = "",
    val modelTag: String = "",
    val progress: Float = 0f,
    val steps: List<RecognitionStep> = emptyList(),
    val previewNodes: List<TocItem> = emptyList(),
    val error: String? = null
)

enum class BatchItemStatus(val label: String) {
    QUEUED("等待"),
    RUNNING("处理中"),
    DONE("已写"),
    SKIPPED("跳过"),
    ERROR("异常")
}

data class BatchItem(
    val id: String,
    val uriString: String,
    val localPath: String,
    val name: String,
    val status: BatchItemStatus = BatchItemStatus.QUEUED,
    val stageLabel: String = "排队中",
    val progress: Float = 0f,
    val entryCount: Int = 0,
    val offset: Int = 0,
    val engineTag: String = "规则",
    val error: String? = null,
    val outputPath: String? = null,
    val nodes: List<TocItem> = emptyList()
)

data class AuditSummary(
    val fileName: String,
    val localPath: String,
    val totalPages: Int,
    val isScanned: Boolean,
    val bookmarkCount: Int,
    val pageLabelCount: Int,
    val invalidTargets: Int,
    val nonMonotonic: Int,
    val healthy: Boolean,
    val issues: List<String>
)

data class SplitChapterItem(
    val index: Int,
    val title: String,
    val path: String,
    val startPage: Int,
    val endPage: Int,
    val pageCount: Int
)

data class SplitSummary(
    val fileName: String,
    val level: Int,
    val outputDir: String,
    val chapters: List<SplitChapterItem>
)

data class AppSettings(
    val llmEnabled: Boolean = true,
    val llmStrategy: LlmStrategy = LlmStrategy.POLISH_SCANNED,
    val provider: String = "qwen",
    val model: String = "qwen3.8-flash",
    val baseUrl: String = "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
    val apiKey: String = "",
    val tocRange: String = "",
    val defaultOffset: Int = 0,
    val skipExisting: Boolean = true,
    val wifiOnly: Boolean = true,
    val writePageLabels: Boolean = true,
    val darkMode: Boolean = false
) {
    val effectiveLlmMode: String
        get() = if (llmEnabled) llmStrategy.wireValue else "off"
}

sealed interface ConnectionTestState {
    data object Idle : ConnectionTestState
    data object Testing : ConnectionTestState
    data class Success(val latencyMs: Long, val message: String) : ConnectionTestState
    data class Failure(val message: String) : ConnectionTestState
}

object OutlineLogic {
    fun recomputeNodes(nodes: List<TocItem>, offset: Int, totalPages: Int): List<TocItem> {
        val updated = nodes.map { node ->
            val mappedPage = when {
                node.isAbsolute || node.isRoman -> node.pdfPage
                node.bookPage != null -> node.bookPage + offset
                else -> node.pdfPage
            }
            node.copy(pdfPage = mappedPage)
        }
        val maxPage = totalPages.coerceAtLeast(1)
        var lastArabicPage = 0
        return updated.mapIndexed { idx, item ->
            val outOfRange = item.pdfPage < 1 || item.pdfPage > maxPage
            val nonMonotonic = !item.isRoman && lastArabicPage > 0 && item.pdfPage < lastArabicPage
            if (!item.isRoman && item.pdfPage in 1..maxPage) {
                lastArabicPage = item.pdfPage
            }
            val nextPage = updated.getOrNull(idx + 1)?.pdfPage?.coerceIn(1, maxPage)
            val endPage = when {
                nextPage != null && nextPage > item.pdfPage -> (nextPage - 1).coerceAtLeast(item.pdfPage)
                else -> maxPage
            }.coerceIn(1, maxPage)
            item.copy(
                pdfEnd = endPage,
                hasIssue = outOfRange || nonMonotonic
            )
        }
    }

    fun parseTocRange(raw: String): Pair<Int, Int>? {
        val clean = raw.trim().replace(" ", "")
        if (clean.isEmpty()) return null
        val parts = clean.split("-", "–", "~")
        if (parts.size != 2) return null
        val start = parts[0].toIntOrNull() ?: return null
        val end = parts[1].toIntOrNull() ?: return null
        return if (start >= 1 && end >= start) start to end else null
    }

    fun formatOffset(offset: Int): String = if (offset >= 0) "+$offset" else "$offset"
}
