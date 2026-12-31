package com.inkmark.pdf.engine

import org.json.JSONObject

object NativePdfBridge {
    val isNativeLoaded: Boolean = try {
        System.loadLibrary("pdftools_android")
        true
    } catch (_: UnsatisfiedLinkError) {
        false
    }

    @JvmStatic
    external fun nativeInspect(path: String): String

    @JvmStatic
    external fun nativeOutline(path: String, maxLevel: Int): String

    @JvmStatic
    external fun nativeAuto(path: String, optionsJson: String): String

    @JvmStatic
    external fun nativeWriteNodes(
        path: String,
        outputPath: String,
        nodesJson: String,
        offset: Int,
        writePageLabels: Boolean,
        romanStart: Int
    ): String

    @JvmStatic
    external fun nativeAudit(path: String): String

    @JvmStatic
    external fun nativeSplit(path: String, level: Int, outDir: String): String

    @JvmStatic
    external fun nativeConfigShow(configDir: String): String

    @JvmStatic
    external fun nativeSaveLlmSettings(
        configDir: String,
        provider: String,
        apiKey: String,
        model: String,
        baseUrl: String,
        defaultLlmMode: String
    ): String

    @JvmStatic
    external fun nativeTestLlmConnection(
        provider: String,
        baseUrl: String,
        model: String,
        apiKey: String
    ): String

    fun parseEnvelope(rawJson: String): Result<JSONObject> {
        return try {
            val root = JSONObject(rawJson)
            if (root.optBoolean("ok", false)) {
                Result.success(root.optJSONObject("data") ?: JSONObject())
            } else {
                Result.failure(IllegalStateException(root.optString("error", "内核调用失败")))
            }
        } catch (e: Exception) {
            Result.failure(IllegalStateException("解析内核返回失败: ${e.message}"))
        }
    }

    fun inspect(path: String): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(nativeInspect(path))

    fun outline(path: String, maxLevel: Int = 0): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(nativeOutline(path, maxLevel))

    fun auto(path: String, optionsJson: String): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(nativeAuto(path, optionsJson))

    fun writeNodes(
        path: String,
        outputPath: String,
        nodesJson: String,
        offset: Int,
        writePageLabels: Boolean,
        romanStart: Int
    ): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(
            nativeWriteNodes(path, outputPath, nodesJson, offset, writePageLabels, romanStart)
        )

    fun audit(path: String): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(nativeAudit(path))

    fun split(path: String, level: Int, outDir: String): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(nativeSplit(path, level, outDir))

    fun configShow(configDir: String): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(nativeConfigShow(configDir))

    fun saveLlmSettings(
        configDir: String,
        provider: String,
        apiKey: String,
        model: String,
        baseUrl: String,
        defaultLlmMode: String
    ): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(
            nativeSaveLlmSettings(configDir, provider, apiKey, model, baseUrl, defaultLlmMode)
        )

    fun testLlmConnection(
        provider: String,
        baseUrl: String,
        model: String,
        apiKey: String
    ): Result<JSONObject> =
        if (!isNativeLoaded) Result.failure(IllegalStateException("Rust JNI 未加载"))
        else parseEnvelope(nativeTestLlmConnection(provider, baseUrl, model, apiKey))
}
