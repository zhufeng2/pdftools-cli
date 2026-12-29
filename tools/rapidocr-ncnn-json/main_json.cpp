#ifndef __JNI__
#ifndef __CLIB__

#include <algorithm>
#include <atomic>
#include <cctype>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iomanip>
#include <iostream>
#include <sstream>
#include <string>
#include <thread>
#include <utility>
#include <vector>

#include <opencv2/imgcodecs.hpp>

#include "OcrLite.h"
#include "OcrUtils.h"

#ifdef __VULKAN__
#include "ncnn/gpu.h"
#endif

#ifdef _WIN32
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>
#endif

extern thread_local int g_rapidocr_crnn_threads;

namespace {

const char *kVersion = "RapidOcrNcnn-json 1.3.1-mtpipe";

struct CrnnThreadGuard {
    int prev;
    explicit CrnnThreadGuard(int count) : prev(g_rapidocr_crnn_threads) {
        g_rapidocr_crnn_threads = (std::max)(1, count);
    }
    ~CrnnThreadGuard() {
        g_rapidocr_crnn_threads = prev;
    }
};

struct RuntimeParams {
    int padding = 50;
    int maxSideLen = 1024;
    float boxScoreThresh = 0.5f;
    float boxThresh = 0.3f;
    float unClipRatio = 1.6f;
    bool doAngle = false;
    bool mostAngle = false;
    bool ensureAscii = false;
};

void printUsage(FILE *out, const char *argv0) {
    fprintf(out, "Usage: %s [options]\n", argv0);
    fprintf(out, "  -d, --models <dir>            Models directory (default: models)\n");
    fprintf(out, "  -1, --det <name>              Det model base name (default: ch_PP-OCRv3_det)\n");
    fprintf(out, "  -2, --cls <name>              Cls model base name (default: cls-sim-op)\n");
    fprintf(out, "  -3, --rec <name>              Rec model base name (default: ch_PP-OCRv3_rec)\n");
    fprintf(out, "  -4, --keys <file>             Keys file name (default: paddleocr_keys.txt)\n");
    fprintf(out, "  -i, --image, --image_path <p> Single-shot image path (omit for stdin JSON pipe)\n");
    fprintf(out, "  -t, --numThread <n>           CPU thread count (default: 4)\n");
    fprintf(out, "  -c, --concurrency <n>         In-process GPU/CRNN concurrency 1..16 (default: auto)\n");
    fprintf(out, "  -p, --padding <n>             White border padding px (default: 50)\n");
    fprintf(out, "  -s, --maxSideLen <n>          Max side length for resize (default: 1024)\n");
    fprintf(out, "  -b, --boxScoreThresh <f>      Box score threshold (default: 0.5)\n");
    fprintf(out, "  -o, --boxThresh <f>           DB bitmap threshold (default: 0.3)\n");
    fprintf(out, "  -u, --unClipRatio <f>         Unclip ratio (default: 1.6)\n");
    fprintf(out, "  -a, --doAngle <0|1>           Enable angle cls (default: 0)\n");
    fprintf(out, "  -A, --mostAngle <0|1>         Use most common angle (default: 0)\n");
    fprintf(out, "  -G, --GPU <idx>               Vulkan GPU index or -1 for CPU (default: -1)\n");
    fprintf(out, "      --ensureAscii <0|1>       Escape non-ASCII as \\uXXXX (default: 0)\n");
    fprintf(out, "  -v, --version                 Print version and GPU info\n");
    fprintf(out, "  -h, --help                    Print this help\n");
}

std::string stripTrailingSlashes(std::string s) {
    while (!s.empty() && (s.back() == '/' || s.back() == '\\')) {
        s.pop_back();
    }
    return s;
}

bool endsWith(const std::string &s, const std::string &suffix) {
    if (s.size() < suffix.size()) return false;
    return s.compare(s.size() - suffix.size(), suffix.size(), suffix) == 0;
}

std::string stripModelExt(std::string s) {
    if (endsWith(s, ".param")) {
        s.resize(s.size() - 6);
    } else if (endsWith(s, ".bin")) {
        s.resize(s.size() - 4);
    }
    return s;
}

std::string joinPath(const std::string &dir, const std::string &name) {
    if (dir.empty()) return name;
    return stripTrailingSlashes(dir) + "/" + name;
}

std::string trimWhitespace(const std::string &s) {
    size_t start = 0;
    while (start < s.size() && std::isspace(static_cast<unsigned char>(s[start]))) {
        ++start;
    }
    size_t end = s.size();
    while (end > start && std::isspace(static_cast<unsigned char>(s[end - 1]))) {
        --end;
    }
    return s.substr(start, end - start);
}

std::string stripCR(const std::string &s) {
    std::string out;
    out.reserve(s.size());
    for (char c : s) {
        if (c != '\r') out.push_back(c);
    }
    return out;
}

void appendUnicodeEscape(std::ostringstream &oss, unsigned int cp) {
    oss << "\\u" << std::hex << std::uppercase << std::setw(4) << std::setfill('0') << cp
        << std::dec << std::nouppercase;
}

std::string escapeJson(const std::string &input, bool ensureAscii) {
    std::ostringstream oss;
    const size_t n = input.size();
    for (size_t i = 0; i < n; ++i) {
        unsigned char c = static_cast<unsigned char>(input[i]);
        switch (c) {
            case '\r':
                continue;
            case '"':
                oss << "\\\"";
                break;
            case '\\':
                oss << "\\\\";
                break;
            case '\b':
                oss << "\\b";
                break;
            case '\f':
                oss << "\\f";
                break;
            case '\n':
                oss << "\\n";
                break;
            case '\t':
                oss << "\\t";
                break;
            default:
                if (c < 0x20) {
                    appendUnicodeEscape(oss, c);
                } else if (c < 0x80 || !ensureAscii) {
                    oss << static_cast<char>(c);
                } else {
                    unsigned int cp = 0;
                    size_t extra = 0;
                    if ((c & 0xE0) == 0xC0 && i + 1 < n) {
                        cp = c & 0x1F;
                        extra = 1;
                    } else if ((c & 0xF0) == 0xE0 && i + 2 < n) {
                        cp = c & 0x0F;
                        extra = 2;
                    } else if ((c & 0xF8) == 0xF0 && i + 3 < n) {
                        cp = c & 0x07;
                        extra = 3;
                    } else {
                        appendUnicodeEscape(oss, c);
                        break;
                    }
                    bool valid = true;
                    for (size_t k = 1; k <= extra; ++k) {
                        unsigned char cc = static_cast<unsigned char>(input[i + k]);
                        if ((cc & 0xC0) != 0x80) {
                            valid = false;
                            break;
                        }
                        cp = (cp << 6) | (cc & 0x3F);
                    }
                    if (!valid) {
                        appendUnicodeEscape(oss, c);
                        break;
                    }
                    i += extra;
                    if (cp <= 0xFFFF) {
                        appendUnicodeEscape(oss, cp);
                    } else {
                        cp -= 0x10000;
                        unsigned int high = 0xD800 | (cp >> 10);
                        unsigned int low = 0xDC00 | (cp & 0x3FF);
                        appendUnicodeEscape(oss, high);
                        appendUnicodeEscape(oss, low);
                    }
                }
                break;
        }
    }
    return oss.str();
}

void appendUtf8(std::string &out, unsigned int cp) {
    if (cp <= 0x7F) {
        out.push_back(static_cast<char>(cp));
    } else if (cp <= 0x7FF) {
        out.push_back(static_cast<char>(0xC0 | (cp >> 6)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else if (cp <= 0xFFFF) {
        out.push_back(static_cast<char>(0xE0 | (cp >> 12)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    } else if (cp <= 0x10FFFF) {
        out.push_back(static_cast<char>(0xF0 | (cp >> 18)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 12) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | ((cp >> 6) & 0x3F)));
        out.push_back(static_cast<char>(0x80 | (cp & 0x3F)));
    }
}

bool parseHex4(const std::string &s, size_t pos, unsigned int &val) {
    if (pos + 4 > s.size()) return false;
    val = 0;
    for (size_t k = 0; k < 4; ++k) {
        char c = s[pos + k];
        val <<= 4;
        if (c >= '0' && c <= '9') {
            val |= static_cast<unsigned int>(c - '0');
        } else if (c >= 'a' && c <= 'f') {
            val |= static_cast<unsigned int>(10 + (c - 'a'));
        } else if (c >= 'A' && c <= 'F') {
            val |= static_cast<unsigned int>(10 + (c - 'A'));
        } else {
            return false;
        }
    }
    return true;
}

bool readJsonStringAt(const std::string &json, size_t &pos, std::string &out) {
    if (pos >= json.size() || json[pos] != '"') return false;
    ++pos;
    out.clear();
    while (pos < json.size()) {
        char c = json[pos++];
        if (c == '"') {
            return true;
        }
        if (c == '\\') {
            if (pos >= json.size()) return false;
            char esc = json[pos++];
            switch (esc) {
                case '"': out.push_back('"'); break;
                case '\\': out.push_back('\\'); break;
                case '/': out.push_back('/'); break;
                case 'b': out.push_back('\b'); break;
                case 'f': out.push_back('\f'); break;
                case 'n': out.push_back('\n'); break;
                case 'r': out.push_back('\r'); break;
                case 't': out.push_back('\t'); break;
                case 'u': {
                    unsigned int cp = 0;
                    if (!parseHex4(json, pos, cp)) return false;
                    pos += 4;
                    if (cp >= 0xD800 && cp <= 0xDBFF && pos + 6 <= json.size() &&
                        json[pos] == '\\' && json[pos + 1] == 'u') {
                        unsigned int low = 0;
                        if (parseHex4(json, pos + 2, low) && low >= 0xDC00 && low <= 0xDFFF) {
                            pos += 6;
                            cp = 0x10000 + (((cp - 0xD800) << 10) | (low - 0xDC00));
                        }
                    }
                    appendUtf8(out, cp);
                    break;
                }
                default:
                    out.push_back(esc);
                    break;
            }
        } else {
            out.push_back(c);
        }
    }
    return false;
}

void skipQuotedLiteral(const std::string &json, size_t &pos) {
    if (pos >= json.size() || json[pos] != '"') return;
    ++pos;
    while (pos < json.size()) {
        char c = json[pos++];
        if (c == '\\' && pos < json.size()) {
            ++pos;
        } else if (c == '"') {
            return;
        }
    }
}

bool extractJsonString(const std::string &json, const std::string &key, std::string &out) {
    size_t pos = 0;
    const size_t n = json.size();
    while (pos < n) {
        if (json[pos] == '"') {
            std::string tok;
            if (!readJsonStringAt(json, pos, tok)) return false;
            size_t cur = pos;
            while (cur < n && std::isspace(static_cast<unsigned char>(json[cur]))) {
                ++cur;
            }
            if (cur < n && json[cur] == ':' && tok == key) {
                ++cur;
                while (cur < n && std::isspace(static_cast<unsigned char>(json[cur]))) {
                    ++cur;
                }
                if (cur < n && json[cur] == '"') {
                    return readJsonStringAt(json, cur, out);
                }
                return false;
            }
        } else {
            ++pos;
        }
    }
    return false;
}

bool extractJsonInt(const std::string &json, const std::string &key, int &out) {
    if (json.empty() || json.front() != '{') return false;
    const size_t n = json.size();
    size_t pos = 0;
    int braceDepth = 0;
    while (pos < n) {
        char c = json[pos];
        if (c == '{') {
            ++braceDepth;
            ++pos;
        } else if (c == '}') {
            --braceDepth;
            ++pos;
        } else if (c == '"') {
            if (braceDepth == 1) {
                std::string tok;
                if (!readJsonStringAt(json, pos, tok)) return false;
                size_t cur = pos;
                while (cur < n && std::isspace(static_cast<unsigned char>(json[cur]))) {
                    ++cur;
                }
                if (cur < n && json[cur] == ':' && tok == key) {
                    ++cur;
                    while (cur < n && std::isspace(static_cast<unsigned char>(json[cur]))) {
                        ++cur;
                    }
                    bool neg = false;
                    if (cur < n && json[cur] == '-') {
                        neg = true;
                        ++cur;
                    }
                    size_t start = cur;
                    long long val = 0;
                    while (cur < n && std::isdigit(static_cast<unsigned char>(json[cur]))) {
                        val = val * 10 + (json[cur] - '0');
                        ++cur;
                    }
                    if (cur == start) return false;
                    out = static_cast<int>(neg ? -val : val);
                    return true;
                }
            } else {
                skipQuotedLiteral(json, pos);
            }
        } else {
            ++pos;
        }
    }
    return false;
}

bool extractBatchItems(const std::string &json, std::vector<std::string> &items) {
    items.clear();
    if (json.empty() || json.front() != '{') return false;
    const size_t n = json.size();
    size_t pos = 0;
    int braceDepth = 0;
    while (pos < n) {
        char c = json[pos];
        if (c == '{') {
            ++braceDepth;
            ++pos;
        } else if (c == '}') {
            --braceDepth;
            ++pos;
        } else if (c == '"') {
            if (braceDepth == 1) {
                std::string tok;
                if (!readJsonStringAt(json, pos, tok)) return false;
                size_t cur = pos;
                while (cur < n && std::isspace(static_cast<unsigned char>(json[cur]))) {
                    ++cur;
                }
                if (cur < n && json[cur] == ':' && tok == "batch") {
                    ++cur;
                    while (cur < n && std::isspace(static_cast<unsigned char>(json[cur]))) {
                        ++cur;
                    }
                    if (cur >= n || json[cur] != '[') return false;
                    ++cur;
                    while (cur < n) {
                        while (cur < n && std::isspace(static_cast<unsigned char>(json[cur]))) {
                            ++cur;
                        }
                        if (cur >= n) return false;
                        if (json[cur] == ']') return true;
                        if (json[cur] == ',') {
                            ++cur;
                            continue;
                        }
                        if (json[cur] != '{') return false;
                        size_t objStart = cur;
                        int depth = 0;
                        while (cur < n) {
                            char oc = json[cur];
                            if (oc == '"') {
                                skipQuotedLiteral(json, cur);
                                continue;
                            }
                            if (oc == '{') {
                                ++depth;
                            } else if (oc == '}') {
                                --depth;
                                if (depth == 0) {
                                    items.push_back(json.substr(objStart, cur - objStart + 1));
                                    ++cur;
                                    break;
                                }
                            }
                            ++cur;
                        }
                        if (depth != 0) return false;
                    }
                    return false;
                }
            } else {
                skipQuotedLiteral(json, pos);
            }
        } else {
            ++pos;
        }
    }
    return false;
}

std::vector<unsigned char> decodeBase64(const std::string &in) {
    std::string src = in;
    size_t comma = src.find(',');
    if (comma != std::string::npos && src.compare(0, 5, "data:") == 0) {
        size_t semi = src.find(";base64,", 0);
        if (semi != std::string::npos && semi < comma) {
            src = src.substr(comma + 1);
        }
    }

    static int table[256];
    static std::atomic<bool> initialized(false);
    if (!initialized.load(std::memory_order_acquire)) {
        std::fill(table, table + 256, -1);
        for (int i = 'A'; i <= 'Z'; ++i) table[i] = i - 'A';
        for (int i = 'a'; i <= 'z'; ++i) table[i] = i - 'a' + 26;
        for (int i = '0'; i <= '9'; ++i) table[i] = i - '0' + 52;
        table[static_cast<unsigned char>('+')] = 62;
        table[static_cast<unsigned char>('/')] = 63;
        table[static_cast<unsigned char>('-')] = 62;
        table[static_cast<unsigned char>('_')] = 63;
        initialized.store(true, std::memory_order_release);
    }

    std::vector<unsigned char> out;
    out.reserve((src.size() * 3) / 4);
    int val = 0;
    int valb = -8;
    for (unsigned char c : src) {
        if (std::isspace(c) || c == '=') continue;
        int d = table[c];
        if (d < 0) continue;
        val = (val << 6) + d;
        valb += 6;
        if (valb >= 0) {
            out.push_back(static_cast<unsigned char>((val >> valb) & 0xFF));
            valb -= 8;
        }
    }
    return out;
}

float computeBlockScore(const TextBlock &tb) {
    float score = tb.boxScore;
    if (!tb.charScores.empty()) {
        double sum = 0.0;
        size_t count = 0;
        for (float s : tb.charScores) {
            if (std::isfinite(s)) {
                sum += static_cast<double>(s);
                ++count;
            }
        }
        if (count > 0) {
            score = static_cast<float>(sum / static_cast<double>(count));
        }
    }
    if (!std::isfinite(score)) return 0.0f;
    if (score < 0.0f) return 0.0f;
    if (score > 1.0f) return 1.0f;
    return score;
}

std::string formatResultJson(const OcrResult &res, bool ensureAscii) {
    struct Item {
        const TextBlock *block;
        std::string text;
        float score;
    };
    std::vector<Item> items;
    items.reserve(res.textBlocks.size());
    for (const auto &tb : res.textBlocks) {
        if (tb.boxPoint.size() < 4) continue;
        std::string clean = stripCR(tb.text);
        if (trimWhitespace(clean).empty()) continue;
        items.push_back(Item{&tb, clean, computeBlockScore(tb)});
    }

    if (items.empty()) {
        return "{\"code\":101,\"data\":[]}";
    }

    std::ostringstream oss;
    oss << "{\"code\":100,\"data\":[";
    oss << std::fixed << std::setprecision(4);
    for (size_t i = 0; i < items.size(); ++i) {
        if (i > 0) oss << ",";
        const auto &pts = items[i].block->boxPoint;
        oss << "{\"box\":["
            << "[" << pts[0].x << "," << pts[0].y << "],"
            << "[" << pts[1].x << "," << pts[1].y << "],"
            << "[" << pts[2].x << "," << pts[2].y << "],"
            << "[" << pts[3].x << "," << pts[3].y << "]"
            << "],\"score\":" << items[i].score
            << ",\"text\":\"" << escapeJson(items[i].text, ensureAscii) << "\"}";
    }
    oss << "]}";
    return oss.str();
}

void writeLine(const std::string &line) {
    fwrite(line.data(), 1, line.size(), stdout);
    fwrite("\n", 1, 1, stdout);
    fflush(stdout);
}

std::string processOneRequest(OcrLite &ocrLite, const std::string &itemTrimmed,
                              int crnnThreads, const RuntimeParams &params) {
    CrnnThreadGuard guard(crnnThreads);
    cv::Mat img;
    std::string b64;
    std::string imgPath;
    if (extractJsonString(itemTrimmed, "image_base64", b64)) {
        std::vector<unsigned char> bytes = decodeBase64(b64);
        if (!bytes.empty()) {
            img = cv::imdecode(bytes, cv::IMREAD_COLOR);
        }
    } else if (extractJsonString(itemTrimmed, "image_path", imgPath)) {
        img = cv::imread(imgPath, cv::IMREAD_COLOR);
    } else if (!itemTrimmed.empty() && itemTrimmed.front() != '{') {
        img = cv::imread(itemTrimmed, cv::IMREAD_COLOR);
    }

    if (img.empty()) {
        return "{\"code\":200,\"data\":\"Image decode or read failed\"}";
    }

    OcrResult result = ocrLite.detect(
        img, params.padding, params.maxSideLen, params.boxScoreThresh,
        params.boxThresh, params.unClipRatio, params.doAngle, params.mostAngle);
    return formatResultJson(result, params.ensureAscii);
}

bool matchFlag(const std::string &arg, const char *longName, const char *shortName,
               int &idx, int argc, char **argv, std::string &outVal) {
    std::string lprefix = std::string("--") + longName + "=";
    if (arg.compare(0, lprefix.size(), lprefix) == 0) {
        outVal = arg.substr(lprefix.size());
        return true;
    }
    if (arg == std::string("--") + longName || (shortName != nullptr && arg == shortName)) {
        if (idx + 1 < argc) {
            outVal = argv[++idx];
            return true;
        }
        outVal.clear();
        return true;
    }
    return false;
}

}  // namespace

int main(int argc, char **argv) {
#ifdef _WIN32
    SetConsoleOutputCP(CP_UTF8);
    SetConsoleCP(CP_UTF8);
#endif

    std::string modelsDir = "models";
    std::string detName = "ch_PP-OCRv3_det";
    std::string clsName = "cls-sim-op";
    std::string recName = "ch_PP-OCRv3_rec";
    std::string keysName = "paddleocr_keys.txt";
    std::string singleImagePath;

    int numThread = 4;
    int reqConcurrency = -1;
    int flagGpu = -1;
    RuntimeParams params;

    for (int i = 1; i < argc; ++i) {
        std::string arg = argv[i];
        std::string val;
        if (arg == "-v" || arg == "--version") {
            printf("%s\n", kVersion);
            printGpuInfo();
            fflush(stdout);
            return 0;
        }
        if (arg == "-h" || arg == "--help") {
            printUsage(stdout, argv[0]);
            return 0;
        }
        if (matchFlag(arg, "models", "-d", i, argc, argv, val)) {
            modelsDir = val;
        } else if (matchFlag(arg, "det", "-1", i, argc, argv, val)) {
            detName = val;
        } else if (matchFlag(arg, "cls", "-2", i, argc, argv, val)) {
            clsName = val;
        } else if (matchFlag(arg, "rec", "-3", i, argc, argv, val)) {
            recName = val;
        } else if (matchFlag(arg, "keys", "-4", i, argc, argv, val)) {
            keysName = val;
        } else if (matchFlag(arg, "image_path", nullptr, i, argc, argv, val) ||
                   matchFlag(arg, "image", "-i", i, argc, argv, val)) {
            singleImagePath = val;
        } else if (matchFlag(arg, "numThread", "-t", i, argc, argv, val)) {
            numThread = (std::max)(1, static_cast<int>(strtol(val.c_str(), nullptr, 10)));
        } else if (matchFlag(arg, "concurrency", "-c", i, argc, argv, val)) {
            reqConcurrency = static_cast<int>(strtol(val.c_str(), nullptr, 10));
        } else if (matchFlag(arg, "padding", "-p", i, argc, argv, val)) {
            params.padding = (std::max)(0, static_cast<int>(strtol(val.c_str(), nullptr, 10)));
        } else if (matchFlag(arg, "maxSideLen", "-s", i, argc, argv, val)) {
            params.maxSideLen = static_cast<int>(strtol(val.c_str(), nullptr, 10));
        } else if (matchFlag(arg, "boxScoreThresh", "-b", i, argc, argv, val)) {
            params.boxScoreThresh = strtof(val.c_str(), nullptr);
        } else if (matchFlag(arg, "boxThresh", "-o", i, argc, argv, val)) {
            params.boxThresh = strtof(val.c_str(), nullptr);
        } else if (matchFlag(arg, "unClipRatio", "-u", i, argc, argv, val)) {
            params.unClipRatio = strtof(val.c_str(), nullptr);
        } else if (matchFlag(arg, "doAngle", "-a", i, argc, argv, val)) {
            params.doAngle = (strtol(val.c_str(), nullptr, 10) != 0);
        } else if (matchFlag(arg, "mostAngle", "-A", i, argc, argv, val)) {
            params.mostAngle = (strtol(val.c_str(), nullptr, 10) != 0);
        } else if (matchFlag(arg, "GPU", "-G", i, argc, argv, val)) {
            flagGpu = static_cast<int>(strtol(val.c_str(), nullptr, 10));
        } else if (matchFlag(arg, "ensureAscii", nullptr, i, argc, argv, val)) {
            params.ensureAscii = (strtol(val.c_str(), nullptr, 10) != 0);
        } else {
            fprintf(stderr, "Ignoring unknown option: %s\n", arg.c_str());
        }
    }

    const std::string detPath = joinPath(modelsDir, stripModelExt(detName));
    const std::string clsPath = joinPath(modelsDir, stripModelExt(clsName));
    const std::string recPath = joinPath(modelsDir, stripModelExt(recName));
    const std::string keysPath = joinPath(modelsDir, keysName);

    const std::pair<std::string, const char *> requiredFiles[] = {
        {detPath + ".param", "det .param"},
        {detPath + ".bin", "det .bin"},
        {clsPath + ".param", "cls .param"},
        {clsPath + ".bin", "cls .bin"},
        {recPath + ".param", "rec .param"},
        {recPath + ".bin", "rec .bin"},
        {keysPath, "keys"},
    };
    for (const auto &req : requiredFiles) {
        if (!isFileExists(req.first)) {
            fprintf(stderr, "Missing %s file: %s\n", req.second, req.first.c_str());
            return -1;
        }
    }

    int gpuCount = 0;
    int effectiveGpu = -1;
#ifdef __VULKAN__
    gpuCount = ncnn::get_gpu_count();
    if (flagGpu >= 0) {
        if (flagGpu < gpuCount) {
            effectiveGpu = flagGpu;
        } else {
            fprintf(stderr, "Vulkan GPU %d unavailable (gpu_count=%d), falling back to CPU\n",
                    flagGpu, gpuCount);
            effectiveGpu = -1;
        }
    }
#else
    if (flagGpu >= 0) {
        fprintf(stderr, "Built without Vulkan support, falling back to CPU\n");
    }
#endif

    int concurrency = (reqConcurrency >= 1) ? reqConcurrency : ((effectiveGpu >= 0) ? 4 : 1);
    concurrency = (std::max)(1, (std::min)(16, concurrency));

    OcrLite ocrLite;
    ocrLite.setNumThread(numThread);
    ocrLite.initLogger(false, false, false);
    ocrLite.setGpuIndex(effectiveGpu);
    if (!ocrLite.initModels(detPath, clsPath, recPath, keysPath)) {
        fprintf(stderr, "OcrLite initModels failed\n");
        return -1;
    }

    // Warm up base64 lookup table before spawning worker threads
    (void)decodeBase64("");

    printf("RapidOcrNcnn-json ready (gpu=%d, gpu_count=%d, threads=%d, concurrency=%d, batch=1, dyn_conc=1)\n",
           effectiveGpu, gpuCount, numThread, concurrency);
    printf("OCR init completed.\n");
    fflush(stdout);

    if (!singleImagePath.empty()) {
        cv::Mat img = cv::imread(singleImagePath, cv::IMREAD_COLOR);
        if (img.empty()) {
            writeLine("{\"code\":200,\"data\":\"Image decode or read failed\"}");
            return -1;
        }
        CrnnThreadGuard guard(concurrency);
        OcrResult result = ocrLite.detect(
            img, params.padding, params.maxSideLen, params.boxScoreThresh,
            params.boxThresh, params.unClipRatio, params.doAngle, params.mostAngle);
        writeLine(formatResultJson(result, params.ensureAscii));
        return 0;
    }

    std::string line;
    std::vector<std::string> batchItems;
    while (std::getline(std::cin, line)) {
        std::string trimmed = trimWhitespace(line);
        if (trimmed.empty()) continue;
        if (trimmed == "exit" || trimmed == "quit") break;

        int reqC = 0;
        int effConc = concurrency;
        if (extractJsonInt(trimmed, "concurrency", reqC) && reqC >= 1) {
            effConc = (std::max)(1, (std::min)(concurrency, reqC));
        }

        if (extractBatchItems(trimmed, batchItems)) {
            if (batchItems.empty()) {
                writeLine("{\"code\":100,\"batch\":[]}");
                continue;
            }
            const int n = static_cast<int>(batchItems.size());
            const int outerThreads = (std::min)(n, effConc);
            const int innerCrnnThreads = (std::max)(1, effConc / outerThreads);
            std::vector<std::string> results(n);

            if (outerThreads <= 1) {
                for (int i = 0; i < n; ++i) {
                    results[i] = processOneRequest(ocrLite, batchItems[i], innerCrnnThreads, params);
                }
            } else {
                std::atomic<int> nextIdx(0);
                std::vector<std::thread> pool;
                pool.reserve(outerThreads);
                for (int w = 0; w < outerThreads; ++w) {
                    pool.emplace_back([&]() {
                        for (;;) {
                            int idx = nextIdx.fetch_add(1);
                            if (idx >= n) break;
                            results[idx] = processOneRequest(ocrLite, batchItems[idx], innerCrnnThreads, params);
                        }
                    });
                }
                for (auto &t : pool) {
                    t.join();
                }
            }

            std::string out = "{\"code\":100,\"batch\":[";
            for (int i = 0; i < n; ++i) {
                if (i > 0) out.push_back(',');
                out.append(results[i]);
            }
            out.append("]}");
            writeLine(out);
            continue;
        }

        writeLine(processOneRequest(ocrLite, trimmed, effConc, params));
    }

    return 0;
}

#endif  // __CLIB__
#endif  // __JNI__
