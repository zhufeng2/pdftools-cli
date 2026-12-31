package com.inkmark.pdf

import com.inkmark.pdf.model.AppSettings
import com.inkmark.pdf.model.BatchItem
import com.inkmark.pdf.model.BatchItemStatus
import com.inkmark.pdf.model.LlmStrategy
import com.inkmark.pdf.model.OutlineLogic
import com.inkmark.pdf.model.TocItem
import com.inkmark.pdf.ui.InkMarkUiState
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class InkMarkModelsTest {

    @Test
    fun recomputeNodes_appliesOffsetAndFlagsAnomalies() {
        val raw = listOf(
            TocItem(id = 1, level = 1, title = "第1章 导论", bookPage = 1, pdfPage = 1),
            TocItem(id = 2, level = 2, title = "1.1 基础", bookPage = 10, pdfPage = 10),
            TocItem(id = 3, level = 2, title = "1.2 异常回退", bookPage = 5, pdfPage = 5),
            TocItem(id = 4, level = 1, title = "第2章 越界", bookPage = 250, pdfPage = 250)
        )

        val result = OutlineLogic.recomputeNodes(raw, offset = 12, totalPages = 200)

        assertEquals(13, result[0].pdfPage)
        assertFalse(result[0].hasIssue)

        assertEquals(22, result[1].pdfPage)
        assertFalse(result[1].hasIssue)

        // 5 + 12 = 17 < previous 22 -> flagged as non-monotonic anomaly
        assertEquals(17, result[2].pdfPage)
        assertTrue(result[2].hasIssue)

        // 250 + 12 = 262 > 200 -> flagged as out-of-range anomaly
        assertEquals(262, result[3].pdfPage)
        assertTrue(result[3].hasIssue)
    }

    @Test
    fun parseTocRange_handlesValidAndInvalidInputs() {
        assertEquals(3 to 8, OutlineLogic.parseTocRange("3-8"))
        assertEquals(2 to 10, OutlineLogic.parseTocRange(" 2 ~ 10 "))
        assertNull(OutlineLogic.parseTocRange(""))
        assertNull(OutlineLogic.parseTocRange("10-3"))
        assertNull(OutlineLogic.parseTocRange("abc"))
    }

    @Test
    fun appSettings_effectiveLlmMode_respectsToggleAndStrategy() {
        val enabled = AppSettings(llmEnabled = true, llmStrategy = LlmStrategy.POLISH)
        assertEquals("polish", enabled.effectiveLlmMode)

        val disabled = AppSettings(llmEnabled = false, llmStrategy = LlmStrategy.POLISH)
        assertEquals("off", disabled.effectiveLlmMode)

        assertEquals(LlmStrategy.AUTO, LlmStrategy.fromWire("auto"))
        assertEquals(LlmStrategy.POLISH_SCANNED, LlmStrategy.fromWire("polish-scanned"))
    }

    @Test
    fun uiState_batchMetricsAggregateAccurately() {
        val state = InkMarkUiState(
            batchItems = listOf(
                BatchItem("1", "u1", "/1.pdf", "a.pdf", BatchItemStatus.DONE, entryCount = 14),
                BatchItem("2", "u2", "/2.pdf", "b.pdf", BatchItemStatus.RUNNING, progress = 0.5f),
                BatchItem("3", "u3", "/3.pdf", "c.pdf", BatchItemStatus.SKIPPED, entryCount = 20),
                BatchItem("4", "u4", "/4.pdf", "d.pdf", BatchItemStatus.QUEUED)
            )
        )

        assertEquals(2, state.batchCompletedCount)
        assertEquals(1, state.batchSuccessCount)
        assertEquals(34, state.batchTotalBookmarks)
        assertEquals(0.625f, state.batchOverallProgress, 0.001f)
    }
}
