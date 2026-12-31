package com.inkmark.pdf.engine

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.pdf.PdfRenderer
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import com.inkmark.pdf.model.AppSettings
import com.inkmark.pdf.model.AuditSummary
import com.inkmark.pdf.model.LlmStrategy
import com.inkmark.pdf.model.OutlineLogic
import com.inkmark.pdf.model.SplitChapterItem
import com.inkmark.pdf.model.SplitSummary
import com.inkmark.pdf.model.TocItem
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.atomic.AtomicLong

data class CachedPdfFile(
    val uriString: String,
    val localPath: String,
    val displayName: String,
    val fileSizeBytes: Long,
    val totalPages: Int
)

data class AutoRunResult(
    val status: String = "dry_run",
    val totalPages: Int,
    val isScanned: Boolean,
    val offset: Int,
    val tocPages: Pair<Int, Int>?,
    val nodes: List<TocItem>,
    val engineTag: String,
    val writtenPath: String?,
    val romanStartPage: Int?,
    val note: String? = null
)

class PdfRepository(private val context: Context) {
    private val prefs = context.getSharedPreferences("inkmark_settings", Context.MODE_PRIVATE)
    private val configDir = File(context.filesDir, "config").apply { mkdirs() }
    private val workCacheDir = File(context.cacheDir, "pdfs").apply { mkdirs() }
    private val outputCacheDir = File(context.cacheDir, "exports").apply { mkdirs() }
    private val nextNodeId = AtomicLong(1L)

    val isNativeEngineAvailable: Boolean
        get() = NativePdfBridge.isNativeLoaded

    fun isWifiConnected(): Boolean {
        val cm = context.getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager
            ?: return false
        val active = cm.activeNetwork ?: return false
        val caps = cm.getNetworkCapabilities(active) ?: return false
        return caps.hasTransport(NetworkCapabilities.TRANSPORT_WIFI)
    }

    fun loadSettings(): AppSettings {
        val loaded = AppSettings(
            llmEnabled = prefs.getBoolean("llm_enabled", true),
            llmStrategy = LlmStrategy.fromWire(prefs.getString("llm_strategy", "polish-scanned")),
            provider = prefs.getString("provider", "qwen") ?: "qwen",
            model = prefs.getString("model", "qwen3.8-flash") ?: "qwen3.8-flash",
            baseUrl = prefs.getString(
                "base_url",
                "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions"
            ) ?: "https://dashscope.aliyuncs.com/compatible-mode/v1/chat/completions",
            apiKey = prefs.getString("api_key", "") ?: "",
            tocRange = prefs.getString("toc_range", "") ?: "",
            defaultOffset = prefs.getInt("default_offset", 0),
            skipExisting = prefs.getBoolean("skip_existing", true),
            wifiOnly = prefs.getBoolean("wifi_only", true),
            writePageLabels = prefs.getBoolean("write_page_labels", true),
            darkMode = prefs.getBoolean("dark_mode", false)
        )
        if (NativePdfBridge.isNativeLoaded && loaded.apiKey.isNotBlank()) {
            NativePdfBridge.saveLlmSettings(
                configDir = configDir.absolutePath,
                provider = loaded.provider,
                apiKey = loaded.apiKey,
                model = loaded.model,
                baseUrl = loaded.baseUrl,
                defaultLlmMode = loaded.effectiveLlmMode
            )
        }
        return loaded
    }

    suspend fun saveSettings(settings: AppSettings): Result<Unit> = withContext(Dispatchers.IO) {
        prefs.edit()
            .putBoolean("llm_enabled", settings.llmEnabled)
            .putString("llm_strategy", settings.llmStrategy.wireValue)
            .putString("provider", settings.provider)
            .putString("model", settings.model)
            .putString("base_url", settings.baseUrl)
            .putString("api_key", settings.apiKey)
            .putString("toc_range", settings.tocRange)
            .putInt("default_offset", settings.defaultOffset)
            .putBoolean("skip_existing", settings.skipExisting)
            .putBoolean("wifi_only", settings.wifiOnly)
            .putBoolean("write_page_labels", settings.writePageLabels)
            .putBoolean("dark_mode", settings.darkMode)
            .apply()

        if (NativePdfBridge.isNativeLoaded) {
            NativePdfBridge.saveLlmSettings(
                configDir = configDir.absolutePath,
                provider = settings.provider,
                apiKey = settings.apiKey,
                model = settings.model,
                baseUrl = settings.baseUrl,
                defaultLlmMode = settings.effectiveLlmMode
            )
        }
        Result.success(Unit)
    }

    suspend fun importUriToCache(uri: Uri): Result<CachedPdfFile> = withContext(Dispatchers.IO) {
        runCatching {
            val displayName = resolveDisplayName(uri)
            val safeBase = displayName
                .replace(Regex("[^\\w\\u4E00-\\u9FFF.-]"), "_")
                .ifBlank { "document.pdf" }
            val finalName = if (safeBase.lowercase().endsWith(".pdf")) safeBase else "$safeBase.pdf"
            val hash = uri.toString().hashCode().toUInt().toString(16)
            val destFile = File(workCacheDir, "${hash}_$finalName")

            val tempFile = File.createTempFile("import_", ".pdf.tmp", workCacheDir)
            try {
                context.contentResolver.openInputStream(uri)?.use { input ->
                    tempFile.outputStream().use { output ->
                        input.copyTo(output)
                    }
                } ?: error("无法读取所选 PDF")

                if (tempFile.length() <= 0L) {
                    error("所选 PDF 内容为空")
                }

                try {
                    java.nio.file.Files.move(
                        tempFile.toPath(),
                        destFile.toPath(),
                        java.nio.file.StandardCopyOption.REPLACE_EXISTING,
                        java.nio.file.StandardCopyOption.ATOMIC_MOVE
                    )
                } catch (_: java.nio.file.AtomicMoveNotSupportedException) {
                    java.nio.file.Files.move(
                        tempFile.toPath(),
                        destFile.toPath(),
                        java.nio.file.StandardCopyOption.REPLACE_EXISTING
                    )
                }
            } finally {
                if (tempFile.exists()) {
                    tempFile.delete()
                }
            }

            val pages = getPageCountWithRenderer(destFile.absolutePath)
            CachedPdfFile(
                uriString = uri.toString(),
                localPath = destFile.absolutePath,
                displayName = displayName,
                fileSizeBytes = destFile.length(),
                totalPages = pages
            )
        }
    }

    suspend fun exportFileToUri(sourcePath: String, targetUri: Uri): Result<Unit> =
        withContext(Dispatchers.IO) {
            runCatching {
                val src = File(sourcePath)
                require(src.exists()) { "导出源文件不存在" }
                src.inputStream().use { input ->
                    context.contentResolver.openOutputStream(targetUri, "wt")?.use { output ->
                        input.copyTo(output)
                    } ?: error("无法写入目标文件")
                }
                Unit
            }
        }

    fun getPageCountWithRenderer(localPath: String): Int {
        val file = File(localPath)
        if (!file.exists()) return 0
        return try {
            ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY).use { pfd ->
                PdfRenderer(pfd).use { renderer ->
                    renderer.pageCount
                }
            }
        } catch (_: Exception) {
            0
        }
    }

    suspend fun renderPageBitmap(
        localPath: String,
        page1Based: Int,
        targetWidthPx: Int = 1080
    ): Bitmap? = withContext(Dispatchers.IO) {
        val file = File(localPath)
        if (!file.exists()) return@withContext null
        try {
            ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY).use { pfd ->
                PdfRenderer(pfd).use { renderer ->
                    if (renderer.pageCount <= 0) return@withContext null
                    val idx = (page1Based - 1).coerceIn(0, renderer.pageCount - 1)
                    renderer.openPage(idx).use { page ->
                        val scale = targetWidthPx.toFloat() / page.width.coerceAtLeast(1)
                        val width = (page.width * scale).toInt().coerceIn(240, 1600)
                        val height = (page.height * scale).toInt().coerceIn(240, 2400)
                        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                        val canvas = Canvas(bitmap)
                        canvas.drawColor(Color.WHITE)
                        page.render(bitmap, null, null, PdfRenderer.Page.RENDER_MODE_FOR_DISPLAY)
                        bitmap
                    }
                }
            }
        } catch (_: Exception) {
            null
        }
    }

    suspend fun inspectAndReadOutline(localPath: String): Result<Pair<Int, List<TocItem>>> =
        withContext(Dispatchers.IO) {
            if (NativePdfBridge.isNativeLoaded) {
                val outlineRes = NativePdfBridge.outline(localPath, 0)
                if (outlineRes.isSuccess) {
                    val data = outlineRes.getOrThrow()
                    val total = data.optInt("total_pages", getPageCountWithRenderer(localPath))
                    val nodes = parseTocArray(data.optJSONArray("entries"), total)
                    return@withContext Result.success(total to nodes)
                }
            }
            Result.success(getPageCountWithRenderer(localPath) to emptyList())
        }

    suspend fun runAuto(
        localPath: String,
        displayName: String,
        settings: AppSettings,
        dryRun: Boolean,
        writeOutput: Boolean = false,
        force: Boolean = false
    ): Result<AutoRunResult> = withContext(Dispatchers.IO) {
        val wifiBlockedLlm = settings.effectiveLlmMode != "off" && settings.wifiOnly && !isWifiConnected()
        val effectiveLlmMode = if (wifiBlockedLlm) "off" else settings.effectiveLlmMode

        val totalRendererPages = getPageCountWithRenderer(localPath)
        val outFile = if (writeOutput) {
            File(outputCacheDir, "out_${System.currentTimeMillis()}_${File(localPath).name}")
        } else {
            null
        }

        if (NativePdfBridge.isNativeLoaded) {
            val opts = JSONObject().apply {
                put("dry_run", dryRun)
                put("force", force)
                put("write_page_labels", settings.writePageLabels)
                put("llm_mode", effectiveLlmMode)
                put("llm_provider", settings.provider)
                put("llm_model", settings.model)
                put("config_dir", configDir.absolutePath)
                if (settings.defaultOffset != 0) {
                    put("offset", settings.defaultOffset)
                }
                OutlineLogic.parseTocRange(settings.tocRange)?.let { (s, e) ->
                    put("toc_pages", JSONArray().put(s).put(e))
                }
                if (outFile != null) {
                    put("output_path", outFile.absolutePath)
                }
            }
            val res = NativePdfBridge.auto(localPath, opts.toString())
            if (res.isSuccess) {
                val data = res.getOrThrow()
                val status = data.optString("status", if (dryRun) "dry_run" else "unknown")
                val total = data.optInt("total_pages", totalRendererPages).coerceAtLeast(1)
                val isScanned = data.optBoolean("is_scanned", false)
                val offset = data.optJSONObject("offset")?.optInt("offset", 0) ?: 0
                val tocArr = data.optJSONArray("toc_pages")
                val tocPages = if (tocArr != null && tocArr.length() == 2) {
                    tocArr.optInt(0, 1) to tocArr.optInt(1, 1)
                } else {
                    null
                }
                val rawNodes = parseTocArray(data.optJSONArray("entries"), total)
                val nodes = OutlineLogic.recomputeNodes(rawNodes, offset, total)
                val llmUsed = data.optBoolean("llm_used", false)
                val source = data.optString("extraction_source", "")
                val engineTag = when {
                    llmUsed -> "LLM"
                    source.contains("ocr", ignoreCase = true) -> "OCR"
                    else -> "规则"
                }
                val written = if (status == "written") {
                    data.optJSONObject("write")?.optString("output_path")
                        ?.takeIf { it.isNotBlank() && File(it).isFile }
                } else {
                    null
                }
                val romanStart = if (data.isNull("roman_start_page")) null else data.optInt("roman_start_page")
                val wifiNote = if (wifiBlockedLlm) "仅 Wi-Fi：非 Wi-Fi 已跳过远程 LLM，使用本地识别" else null
                return@withContext Result.success(
                    AutoRunResult(
                        status = status,
                        totalPages = total,
                        isScanned = isScanned,
                        offset = offset,
                        tocPages = tocPages,
                        nodes = nodes,
                        engineTag = engineTag,
                        writtenPath = written,
                        romanStartPage = romanStart,
                        note = wifiNote
                    )
                )
            } else {
                val baseErr = res.exceptionOrNull()?.message ?: "识别失败"
                val errMsg = if (wifiBlockedLlm) {
                    "$baseErr（已开启「仅 Wi-Fi」，非 Wi-Fi 网络已跳过远程 LLM）"
                } else {
                    baseErr
                }
                return@withContext Result.failure(IllegalStateException(errMsg))
            }
        }

        // Preview mode (native libpdftools_android.so not loaded): forbid real writes/exports
        if (writeOutput || !dryRun) {
            return@withContext Result.failure(
                IllegalStateException("当前为预览模式（未加载 Rust 原生引擎），已禁用真实写入与批量导出")
            )
        }

        val total = totalRendererPages.coerceAtLeast(1)
        val fallbackOffset = settings.defaultOffset
        val sampleCount = total.coerceAtMost(6)
        val step = (total / sampleCount.coerceAtLeast(1)).coerceAtLeast(1)
        val nodes = (0 until sampleCount).map { idx ->
            val p = (idx * step + 1).coerceIn(1, total)
            TocItem(
                id = nextNodeId.getAndIncrement(),
                level = if (idx % 2 == 0) 1 else 2,
                title = if (idx == 0) displayName.removeSuffix(".pdf") else "第 ${idx} 节",
                bookPage = (p - fallbackOffset).coerceAtLeast(1),
                pdfPage = p,
                pdfEnd = (p + step - 1).coerceIn(p, total)
            )
        }
        Result.success(
            AutoRunResult(
                status = "preview_only",
                totalPages = total,
                isScanned = false,
                offset = fallbackOffset,
                tocPages = 1 to total.coerceAtMost(6),
                nodes = OutlineLogic.recomputeNodes(nodes, fallbackOffset, total),
                engineTag = "预览",
                writtenPath = null,
                romanStartPage = null,
                note = "预览模式（未内置 Rust .so）"
            )
        )
    }

    suspend fun writeNodesToCacheOutput(
        localPath: String,
        displayName: String,
        nodes: List<TocItem>,
        offset: Int,
        writePageLabels: Boolean,
        romanStartPage: Int?
    ): Result<String> = withContext(Dispatchers.IO) {
        if (!NativePdfBridge.isNativeLoaded) {
            return@withContext Result.failure(
                IllegalStateException("当前为预览模式（未加载 Rust 原生引擎），无法写入 PDF 书签")
            )
        }
        val safeName = displayName
            .replace(Regex("[^\\w\\u4E00-\\u9FFF.-]"), "_")
            .removeSuffix(".pdf")
            .ifBlank { "inkmark" }
        val outFile = File(outputCacheDir, "${safeName}_toc_${System.currentTimeMillis()}.pdf")

        val arr = JSONArray()
        for (node in nodes) {
            arr.put(
                JSONObject().apply {
                    put("level", node.level)
                    put("title", node.title)
                    if (node.bookPage != null) put("book_page", node.bookPage)
                    put("pdf_page", node.pdfPage)
                    put("pdf_end", node.pdfEnd)
                    put("is_absolute", node.isAbsolute)
                    put("is_roman", node.isRoman)
                    put("roman_label", node.romanLabel)
                }
            )
        }
        val res = NativePdfBridge.writeNodes(
            path = localPath,
            outputPath = outFile.absolutePath,
            nodesJson = arr.toString(),
            offset = offset,
            writePageLabels = writePageLabels,
            romanStart = romanStartPage ?: 0
        )
        res.map { data ->
            data.optString("output_path", outFile.absolutePath)
        }
    }

    suspend fun auditPdf(localPath: String, displayName: String): Result<AuditSummary> =
        withContext(Dispatchers.IO) {
            if (NativePdfBridge.isNativeLoaded) {
                val res = NativePdfBridge.audit(localPath)
                return@withContext res.map { data ->
                    val issuesArr = data.optJSONArray("issues")
                    val issues = buildList {
                        if (issuesArr != null) {
                            for (i in 0 until issuesArr.length()) {
                                add(issuesArr.optString(i))
                            }
                        }
                    }
                    AuditSummary(
                        fileName = displayName,
                        localPath = localPath,
                        totalPages = data.optInt("total_pages", getPageCountWithRenderer(localPath)),
                        isScanned = data.optBoolean("is_scanned", false),
                        bookmarkCount = data.optInt("bookmark_count", 0),
                        pageLabelCount = data.optInt("page_label_count", 0),
                        invalidTargets = data.optInt("invalid_page_targets", 0),
                        nonMonotonic = data.optInt("non_monotonic_entries", 0),
                        healthy = data.optBoolean("healthy", issues.isEmpty()),
                        issues = issues
                    )
                }
            }

            val total = getPageCountWithRenderer(localPath)
            Result.success(
                AuditSummary(
                    fileName = displayName,
                    localPath = localPath,
                    totalPages = total,
                    isScanned = false,
                    bookmarkCount = 0,
                    pageLabelCount = 0,
                    invalidTargets = 0,
                    nonMonotonic = 0,
                    healthy = total > 0,
                    issues = if (total > 0) listOf("预览模式：需 Rust 内核检测书签") else listOf("无效 PDF")
                )
            )
        }

    suspend fun splitPdf(
        localPath: String,
        displayName: String,
        level: Int
    ): Result<SplitSummary> = withContext(Dispatchers.IO) {
        val outDir = File(outputCacheDir, "split_${System.currentTimeMillis()}").apply { mkdirs() }
        if (NativePdfBridge.isNativeLoaded) {
            val res = NativePdfBridge.split(localPath, level, outDir.absolutePath)
            return@withContext res.map { data ->
                val filesArr = data.optJSONArray("files")
                val chapters = buildList {
                    if (filesArr != null) {
                        for (i in 0 until filesArr.length()) {
                            val item = filesArr.optJSONObject(i) ?: continue
                            val range = item.optJSONArray("source_pages")
                            add(
                                SplitChapterItem(
                                    index = item.optInt("index", i + 1),
                                    title = item.optString("title", "章节 ${i + 1}"),
                                    path = item.optString("path", ""),
                                    startPage = range?.optInt(0, 1) ?: 1,
                                    endPage = range?.optInt(1, 1) ?: 1,
                                    pageCount = item.optInt("page_count", 1)
                                )
                            )
                        }
                    }
                }
                SplitSummary(
                    fileName = displayName,
                    level = data.optInt("level", level),
                    outputDir = data.optString("output_dir", outDir.absolutePath),
                    chapters = chapters
                )
            }
        }
        Result.failure(IllegalStateException("拆分需加载 Rust JNI 内核"))
    }

    suspend fun testLlmConnection(settings: AppSettings): Result<Pair<Long, String>> =
        withContext(Dispatchers.IO) {
            val t0 = System.currentTimeMillis()
            if (settings.apiKey.isBlank()) {
                return@withContext Result.failure(IllegalStateException("未填写 API Key"))
            }
            if (settings.wifiOnly && !isWifiConnected()) {
                return@withContext Result.failure(
                    IllegalStateException("已开启「仅 Wi-Fi 联网」，当前非 Wi-Fi 网络")
                )
            }
            if (NativePdfBridge.isNativeLoaded) {
                val res = NativePdfBridge.testLlmConnection(
                    provider = settings.provider,
                    baseUrl = settings.baseUrl,
                    model = settings.model,
                    apiKey = settings.apiKey
                )
                val elapsed = (System.currentTimeMillis() - t0).coerceAtLeast(1L)
                return@withContext res.map { data ->
                    elapsed to data.optString("message", "已连通")
                }
            }

            // Real lightweight HTTP probe when running without native .so
            runCatching {
                val endpoint = normalizeChatCompletionsUrl(settings.baseUrl)
                val conn = (URL(endpoint).openConnection() as HttpURLConnection).apply {
                    requestMethod = "POST"
                    connectTimeout = 8000
                    readTimeout = 12000
                    doOutput = true
                    setRequestProperty("Content-Type", "application/json")
                    setRequestProperty("Authorization", "Bearer ${settings.apiKey.trim()}")
                }
                val payload = JSONObject().apply {
                    put("model", settings.model.trim())
                    put("max_tokens", 8)
                    put(
                        "messages",
                        JSONArray().put(
                            JSONObject().put("role", "user").put("content", "ping")
                        )
                    )
                }
                conn.outputStream.use { it.write(payload.toString().toByteArray(Charsets.UTF_8)) }
                val code = conn.responseCode
                conn.disconnect()
                val elapsed = (System.currentTimeMillis() - t0).coerceAtLeast(1L)
                if (code in 200..299) {
                    elapsed to "HTTP $code"
                } else {
                    error("HTTP $code")
                }
            }
        }

    fun nextId(): Long = nextNodeId.getAndIncrement()

    private fun normalizeChatCompletionsUrl(raw: String): String {
        val trimmed = raw.trim().trimEnd('/')
        return if (trimmed.endsWith("/chat/completions")) {
            trimmed
        } else {
            "$trimmed/chat/completions"
        }
    }

    private fun parseTocArray(array: JSONArray?, totalPages: Int): List<TocItem> {
        if (array == null) return emptyList()
        val list = ArrayList<TocItem>(array.length())
        for (i in 0 until array.length()) {
            val obj = array.optJSONObject(i) ?: continue
            val bookPage = if (obj.isNull("book_page")) null else obj.optInt("book_page")
            val pdfPage = obj.optInt("pdf_page", 1)
            val pdfEnd = obj.optInt("pdf_end", pdfPage).coerceAtMost(totalPages.coerceAtLeast(1))
            list.add(
                TocItem(
                    id = nextNodeId.getAndIncrement(),
                    level = obj.optInt("level", 1).coerceIn(1, 3),
                    title = obj.optString("title", "").ifBlank { "未命名条目" },
                    bookPage = bookPage,
                    pdfPage = pdfPage,
                    pdfEnd = pdfEnd,
                    isAbsolute = obj.optBoolean("is_absolute", false),
                    isRoman = obj.optBoolean("is_roman", false),
                    romanLabel = obj.optString("roman_label", "")
                )
            )
        }
        return list
    }

    private fun resolveDisplayName(uri: Uri): String {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { cursor ->
                if (cursor.moveToFirst()) {
                    val name = cursor.getString(0)
                    if (!name.isNullOrBlank()) return name
                }
            }
        return uri.lastPathSegment?.substringAfterLast('/')?.ifBlank { null } ?: "document.pdf"
    }
}
