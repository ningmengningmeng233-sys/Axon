#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${RELEASE_VERSION:-$(node -p "const v = require('${ROOT_DIR}/package.json').version; v && v !== '2.0.0' ? v : '2.6.0'")}"
TARGET_MODE="${TARGET_MODE:-universal}"

if [[ -n "${APP_BUNDLE_PATH:-}" ]]; then
  SRC_APP="${APP_BUNDLE_PATH}"
else
  case "${TARGET_MODE}" in
    universal)
      SRC_APP="${ROOT_DIR}/src-tauri/target/universal-apple-darwin/release/bundle/macos/Axon.app"
      ;;
    arm64)
      SRC_APP="${ROOT_DIR}/src-tauri/target/aarch64-apple-darwin/release/bundle/macos/Axon.app"
      ;;
    x64)
      SRC_APP="${ROOT_DIR}/src-tauri/target/x86_64-apple-darwin/release/bundle/macos/Axon.app"
      ;;
    *)
      echo "ERROR: unsupported TARGET_MODE=${TARGET_MODE}" >&2
      exit 1
      ;;
  esac
fi

if [[ ! -d "${SRC_APP}" ]]; then
  echo "ERROR: Built macOS app bundle not found at ${SRC_APP}" >&2
  exit 1
fi

MAIN_BIN="${SRC_APP}/Contents/MacOS/Axon"
if [[ ! -f "${MAIN_BIN}" ]]; then
  echo "ERROR: Main binary not found at ${MAIN_BIN}" >&2
  exit 1
fi

THIRD_PARTY_FILE="${ROOT_DIR}/THIRD_PARTY_NOTICES.md"
if [[ ! -f "${THIRD_PARTY_FILE}" ]]; then
  echo "ERROR: Missing ${THIRD_PARTY_FILE}" >&2
  exit 1
fi
if ! grep -q "MIT License" "${THIRD_PARTY_FILE}" \
  || ! grep -q "0kzh/glisse" "${THIRD_PARTY_FILE}" \
  || ! grep -q "Sword-New-New/Gemini-Bridge" "${THIRD_PARTY_FILE}" \
  || ! grep -q "zexadev/gemini-web2api-go" "${THIRD_PARTY_FILE}" \
  || ! grep -qiE "lucianlabs|Seokwoooo/lucian-uxui-prompt" "${THIRD_PARTY_FILE}"; then
  echo "ERROR: THIRD_PARTY_NOTICES.md missing required MIT notices (including lucianlabs)" >&2
  exit 1
fi

if [[ -n "${RUSTFLAGS:-}" ]]; then
  REMAP_COUNT="$(printf '%s' "${RUSTFLAGS}" | grep -oE -- '--remap-path-prefix=[^[:space:]]+' | wc -l | tr -d ' ')"
  if [[ "${REMAP_COUNT}" -lt 4 ]]; then
    echo "ERROR: RUSTFLAGS has only ${REMAP_COUNT} --remap-path-prefix flags (expected >= 4)" >&2
    exit 1
  fi
  echo "==> Verified RUSTFLAGS --remap-path-prefix count: ${REMAP_COUNT}"
fi

echo "==> Checking Mach-O architecture"
LIPO_INFO="$(lipo -info "${MAIN_BIN}")"
echo "    ${LIPO_INFO}"
if [[ "${TARGET_MODE}" == "universal" ]]; then
  echo "${LIPO_INFO}" | grep -q "arm64" || { echo "ERROR: universal binary missing arm64" >&2; exit 1; }
  echo "${LIPO_INFO}" | grep -q "x86_64" || { echo "ERROR: universal binary missing x86_64" >&2; exit 1; }
fi

echo "==> Verifying path scrubbing & anti-rip / private-gateway markers (ASCII + UTF-16LE even/odd)"
node "${ROOT_DIR}/scripts/scan_binary_privacy.mjs" "${MAIN_BIN}"
echo "    PATH_SCRUB_OK=true"

echo "==> Verifying embedded AXON_BUILD_EDITION marker (expected=full)"
DETECTED_ED="$(node -e "const { pathToFileURL } = require('node:url'); import(pathToFileURL(process.argv[2]).href).then(m => console.log(m.detectBinaryEdition(process.argv[1]) || 'none'))" "${MAIN_BIN}" "${ROOT_DIR}/scripts/package_release.mjs")"
echo "    DETECTED_EDITION=${DETECTED_ED}"
if [[ "${DETECTED_ED}" != "full" ]]; then
  echo "ERROR: macOS release binary edition mismatch: expected 'full', got '${DETECTED_ED}'" >&2
  exit 1
fi

OUT_DIR="${ROOT_DIR}/release-dist-mac"
STAGE_DIR="${OUT_DIR}/_stage"
rm -rf "${OUT_DIR}"
mkdir -p "${STAGE_DIR}"

APP_DISPLAY_NAME="智枢"
TARGET_APP="${STAGE_DIR}/${APP_DISPLAY_NAME}.app"
ditto "${SRC_APP}" "${TARGET_APP}"

PLIST_PATH="${TARGET_APP}/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleDisplayName ${APP_DISPLAY_NAME}" "${PLIST_PATH}" 2>/dev/null \
  || /usr/libexec/PlistBuddy -c "Add :CFBundleDisplayName string ${APP_DISPLAY_NAME}" "${PLIST_PATH}"
/usr/libexec/PlistBuddy -c "Set :CFBundleName ${APP_DISPLAY_NAME}" "${PLIST_PATH}" 2>/dev/null \
  || /usr/libexec/PlistBuddy -c "Add :CFBundleName string ${APP_DISPLAY_NAME}" "${PLIST_PATH}"

# Clear any extended attributes and perform clean deep ad-hoc signing (required on Apple Silicon)
xattr -cr "${TARGET_APP}" || true
codesign --force --deep --sign - --timestamp=none "${TARGET_APP}"
codesign --verify --deep --strict --verbose=2 "${TARGET_APP}"
echo "    CODESIGN_OK=true"

# Create beginner-friendly 1-click Gatekeeper unblocker & installer script
UNLOCK_SCRIPT="${STAGE_DIR}/首次打开点我（一键解除苹果拦截）.command"
cat > "${UNLOCK_SCRIPT}" << 'EOF'
#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
APP_NAME="智枢.app"
SRC_APP="${SCRIPT_DIR}/${APP_NAME}"
DEST_APP="/Applications/${APP_NAME}"

echo "============================================================"
echo "  智枢 · Mac 首次一键启动与解除苹果系统拦截工具"
echo "============================================================"
echo ""

if [[ "${SCRIPT_DIR}" == /Volumes/* ]]; then
  echo "检测到你正在磁盘镜像（DMG）中运行，正在自动安装到「应用程序」..."
  if [[ -w "/Applications" ]]; then
    rm -rf "${DEST_APP}"
    ditto "${SRC_APP}" "${DEST_APP}"
    TARGET_APP="${DEST_APP}"
  else
    mkdir -p "${HOME}/Applications"
    TARGET_APP="${HOME}/Applications/${APP_NAME}"
    rm -rf "${TARGET_APP}"
    ditto "${SRC_APP}" "${TARGET_APP}"
  fi
  echo "已安装到：${TARGET_APP}"
else
  if [[ -d "${SRC_APP}" ]]; then
    TARGET_APP="${SRC_APP}"
  elif [[ -d "${DEST_APP}" ]]; then
    TARGET_APP="${DEST_APP}"
  else
    echo "未找到 ${APP_NAME}，请确认本脚本与 ${APP_NAME} 在同一个文件夹内。"
    read -r -p "按回车键退出..."
    exit 1
  fi
fi

echo "正在移除 macOS 下载隔离标记（解决“无法验证开发者 / 已损坏”提示）..."
xattr -dr com.apple.quarantine "${TARGET_APP}" 2>/dev/null || true

echo "正在为你启动 智枢 ..."
open "${TARGET_APP}"
echo ""
echo "完成！桌面右上角很快会出现「智枢悬浮球」，本窗口可以直接关闭。"
sleep 2
EOF
chmod +x "${UNLOCK_SCRIPT}"

# Create beginner-friendly Mac quickstart & license guide
README_TXT="${STAGE_DIR}/Mac使用说明.txt"
cat > "${README_TXT}" << EOF
智枢（Axon v${VERSION} · macOS 通用版，支持 M1/M2/M3/M4 与 Intel 芯片）
==========================================================================

【收到后怎么打开？（超简单，2 步搞定）】
1. 如果你拿到的是 .dmg 安装镜像：
   - 双击打开镜像后，把「智枢.app」直接拖到旁边的「Applications（应用程序）」文件夹里。
   - 也可以直接右键点击「首次打开点我（一键解除苹果拦截）.command」-> 选「打开」，它会自动帮你装进应用程序、解除系统拦截并启动！
2. 如果你拿到的是 .zip 压缩包：
   - 双击解压后，推荐把「智枢.app」拖到「应用程序」文件夹，或在桌面运行。

【如果提示「无法验证开发者」或「已损坏，无法打开」怎么办？】
因为暂未购买苹果商业开发者公证证书，macOS 对从微信/QQ/浏览器下载的软件会默认拦一下。任选下面一种方法即可（仅首次需要一次）：
  方法 A（最省事，推荐）：
    右键点击同目录的「首次打开点我（一键解除苹果拦截）.command」-> 点「打开」-> 弹窗再点一次「打开」，自动解除拦截并启动！
  方法 B（macOS 15+ 系统设置放行）：
    先双击一次「智枢.app」，弹窗提示后点击「完成」（旧版系统点「取消」）-> 打开「系统设置」->「隐私与安全性」-> 滑到最下方找到拦截提示 -> 点「仍要打开」-> 再次弹窗确认点「仍要打开」（按提示输入开机密码即可）。

【v${VERSION} 全能力脱敏版核心亮点】
- 规则与提示词中心（Rules Center）：宽窗统一管理 15 款主流 AI 客户端与自定义 .md/.txt/.mdc 规则，支持托管区块字节级保真同步与撤回、多文件 Diff 预演、三方冲突手动修复、30 份不可变历史快照与防丢稿保护。
- AI 客户端多开管理器（Multi-Instance）：覆盖 VS Code/Cursor/ZCode/Claude Code/Codex/Gemini CLI/OpenCode 等 16 款适配模板与 macOS .command/.app 外部快启，支持目录防重合与实例专属规则联动（注：macOS 若目标客户端共用系统 Keychain，请先用测试账号验证账号隔离）。
- 工具箱高频能力：本地网关、网页额度中继（内置媒体隐私清洗）、环境隔离与沙盒、远程连接、模型校验与测速、任务完成提醒、变更历史与撤回、外观与访问规则。
- 4 大引擎中心 + 6 款灵珠皮肤 + Lucian UI：2 倍超采样清透液态玻璃悬浮球与双轨防串版更新器。

【3 步上手核心功能】
1. 启动后屏幕右上角会出现一颗 2 倍超采样清透液态玻璃「智枢悬浮球」（支持 6 款灵珠皮肤与原生界面缩放），点击即可打开主面板。
2. 点「选文件夹」挑选一个给 AI 的文件夹 -> 点连接条里的「开始连接」（默认启用免注册连接线路，首次会自动按需下载对应芯片的官方组件，几秒变绿）。
   * 遇到删除或执行命令时，确认窗提供三按钮减负操作（「不同意」「始终允许此文件夹 / 允许同类命令」「同意这一次」），45 秒内点同意同轮直出结果。
   * 需要立刻暂停远程操作时，点「断开」（提示「立刻断开云端连接」），恢复点「已断开 · 点此恢复」。
3. 点「复制」，将生成的连接地址粘贴到你的云电脑（如 Muse）或桌面 AI 客户端即可！
   * 更多进阶能力：在主面板「工具箱」按需开启「本地网关」「网页额度中继（含媒体隐私清洗）」「环境隔离与沙盒」「远程连接」「模型校验与测速」「任务完成提醒」「变更历史与撤回」「外观与访问规则」，以及「4 大引擎中心」；配套提供独立「智枢-网页桥扩展.zip」（免装 Python），Pinky 手机控制与 WebQuota 网关均按需下载不塞入轻量包。

【授权声明与防盗说明】
- 本软件为「智枢（Axon）」桌面发行版，请勿反编译、拆包修改、改名换壳或任何形式的二次开发与商业分发；
- 已开启防调试、防拆包改造及核心资源完整性校验，严禁反编译、拆包修改、改名换壳或任何形式的二次开发与商业分发。
- 个人配置与连接密码均保存在本机系统安全目录与钥匙串中；遇到连不上时，可在主面板「设置 -> 运行日志」点击「复制脱敏诊断摘要」（会自动隐藏全部密码与密钥）发给提供方排障。
EOF

# Stage optional docs/新手教程/ with strict image + .txt whitelist
TUTORIAL_SRC_DIR="${ROOT_DIR}/docs/新手教程"
TUTORIAL_STAGE_DIR="${STAGE_DIR}/docs/新手教程"
if [[ -d "${TUTORIAL_SRC_DIR}" ]]; then
  echo "==> Validating & staging docs/新手教程/"
  mkdir -p "${TUTORIAL_STAGE_DIR}"
  while IFS= read -r -d '' tut_file; do
    rel_tut="${tut_file#${TUTORIAL_SRC_DIR}/}"
    base_tut="${rel_tut##*/}"
    if [[ "${base_tut}" != *.* ]]; then
      echo "ERROR: tutorial file missing extension in docs/新手教程/: ${rel_tut}" >&2
      exit 1
    fi
    ext_lower="$(printf '%s' "${base_tut##*.}" | tr '[:upper:]' '[:lower:]')"
    case "${ext_lower}" in
      png|jpg|jpeg|webp|gif|bmp|svg|txt)
        mkdir -p "${TUTORIAL_STAGE_DIR}/$(dirname "${rel_tut}")"
        cp -p "${tut_file}" "${TUTORIAL_STAGE_DIR}/${rel_tut}"
        ;;
      *)
        echo "ERROR: disallowed file extension in docs/新手教程/: ${rel_tut}" >&2
        exit 1
        ;;
    esac
  done < <(find "${TUTORIAL_SRC_DIR}" -type f -print0)
fi

case "${TARGET_MODE}" in
  universal)
    ARCH_TAG="macOS通用版(M芯片+Intel)"
    ;;
  arm64)
    ARCH_TAG="macOS-Apple芯片版(M1-M4)"
    ;;
  x64)
    ARCH_TAG="macOS-Intel芯片版"
    ;;
esac

ZIP_NAME="智枢-v${VERSION}-${ARCH_TAG}-便携压缩包.zip"
DMG_NAME="智枢-v${VERSION}-${ARCH_TAG}-安装包.dmg"
EXT_FOLDER_NAME="智枢-网页桥扩展"
EXT_ZIP_NAME="${EXT_FOLDER_NAME}.zip"

echo "==> Verifying Web Bridge extension overlay & building ZIP: ${EXT_ZIP_NAME}"
node "${ROOT_DIR}/gemini-extension/build_overlay.mjs" --check
node "${ROOT_DIR}/gemini-extension/build.mjs"
EXT_STAGE="${OUT_DIR}/_ext_stage"
rm -rf "${EXT_STAGE}"
mkdir -p "${EXT_STAGE}/${EXT_FOLDER_NAME}"
ditto "${ROOT_DIR}/gemini-extension/dist/chromium" "${EXT_STAGE}/${EXT_FOLDER_NAME}/chromium"
ditto "${ROOT_DIR}/gemini-extension/dist/firefox" "${EXT_STAGE}/${EXT_FOLDER_NAME}/firefox"
cp -p "${THIRD_PARTY_FILE}" "${EXT_STAGE}/${EXT_FOLDER_NAME}/THIRD_PARTY_NOTICES.md"
cat > "${EXT_STAGE}/${EXT_FOLDER_NAME}/扩展安装说明.txt" << EOF
智枢 · 网页桥扩展（v${VERSION} · 独立附件包）
====================================================

本扩展与智枢轻量安装包分离，免装 Python，支持 Chrome / Edge / Brave（chromium 目录）与 Firefox（firefox 目录）。

【安装步骤】
1. 打开浏览器扩展管理页面，开启右上角「开发者模式」。
2. 加载本文件夹内的 chromium 目录（Firefox 加载 firefox/manifest.json）。
3. 复制浏览器显示的扩展 ID，打开智枢主面板「连接向导 -> Gemini 网页版 / 官方桌面端」，粘贴扩展 ID 点「一键注册本机通信」。
EOF
ditto -c -k --sequesterRsrc --keepParent "${EXT_STAGE}/${EXT_FOLDER_NAME}" "${OUT_DIR}/${EXT_ZIP_NAME}"
if unzip -Z1 "${OUT_DIR}/${EXT_ZIP_NAME}" | grep -qiE "(wm-verify|gemini\.db|\.db$|webquota_usage\.json|config\.json|secrets\.enc|agent_rules_draft\.json|agent_rules_backups|agent_rules_tx|multi_instances\.json|\.axon-instance-owner\.json|prompts/|e2e-test-hooks|vendor/webquota|runtime/python|experiments/fusion|cage_trust)"; then
  echo "ERROR: forbidden artifact leaked into ${EXT_ZIP_NAME}!" >&2
  exit 1
fi

echo "==> Building portable ZIP: ${ZIP_NAME}"
ZIP_STAGE="${OUT_DIR}/_zip_stage"
rm -rf "${ZIP_STAGE}"
mkdir -p "${ZIP_STAGE}/${APP_DISPLAY_NAME}"
ditto "${TARGET_APP}" "${ZIP_STAGE}/${APP_DISPLAY_NAME}/${APP_DISPLAY_NAME}.app"
cp -p "${UNLOCK_SCRIPT}" "${ZIP_STAGE}/${APP_DISPLAY_NAME}/"
cp -p "${README_TXT}" "${ZIP_STAGE}/${APP_DISPLAY_NAME}/"
cp -p "${THIRD_PARTY_FILE}" "${ZIP_STAGE}/${APP_DISPLAY_NAME}/THIRD_PARTY_NOTICES.md"
if [[ -d "${TUTORIAL_STAGE_DIR}" ]]; then
  mkdir -p "${ZIP_STAGE}/${APP_DISPLAY_NAME}/docs"
  ditto "${TUTORIAL_STAGE_DIR}" "${ZIP_STAGE}/${APP_DISPLAY_NAME}/docs/新手教程"
fi
ditto -c -k --sequesterRsrc --keepParent "${ZIP_STAGE}/${APP_DISPLAY_NAME}" "${OUT_DIR}/${ZIP_NAME}"

# Privacy & lightweight-boundary cleanliness check on zip
if unzip -Z1 "${OUT_DIR}/${ZIP_NAME}" | grep -qiE "(config\.json|secrets\.enc|token_stats\.json|daily_spend\.json|bridge_peers\.json|remote_config\.json|activities\.jsonl|agent_rules_draft\.json|agent_rules_backups|agent_rules_tx|multi_instances\.json|\.axon-instance-owner\.json|prompts/|bg\.webp|\.log$|\.bak$|\.key$|\.pem$|\.db$|checkpoints/|^${APP_DISPLAY_NAME}/data/|e2e-test-hooks|gemini-extension|axon-web-bridge|智枢-网页桥扩展|智枢-Gemini网页伴侣扩展|pinky|wm-verify|gemini-web2api-go|webquota_usage\.json|vendor/webquota|runtime/python|experiments/fusion|cage_trust)"; then
  echo "ERROR: privacy file or disallowed component leaked into ${ZIP_NAME}!" >&2
  exit 1
fi

echo "==> Building DMG installer: ${DMG_NAME}"
DMG_STAGE="${OUT_DIR}/_dmg_stage"
rm -rf "${DMG_STAGE}"
mkdir -p "${DMG_STAGE}"
ditto "${TARGET_APP}" "${DMG_STAGE}/${APP_DISPLAY_NAME}.app"
ln -s /Applications "${DMG_STAGE}/Applications"
cp -p "${UNLOCK_SCRIPT}" "${DMG_STAGE}/"
cp -p "${README_TXT}" "${DMG_STAGE}/"
cp -p "${THIRD_PARTY_FILE}" "${DMG_STAGE}/THIRD_PARTY_NOTICES.md"
if [[ -d "${TUTORIAL_STAGE_DIR}" ]]; then
  mkdir -p "${DMG_STAGE}/docs"
  ditto "${TUTORIAL_STAGE_DIR}" "${DMG_STAGE}/docs/新手教程"
fi

hdiutil create \
  -volname "${APP_DISPLAY_NAME}" \
  -srcfolder "${DMG_STAGE}" \
  -ov \
  -format UDZO \
  -imagekey zlib-level=9 \
  "${OUT_DIR}/${DMG_NAME}"

rm -rf "${STAGE_DIR}" "${ZIP_STAGE}" "${DMG_STAGE}" "${EXT_STAGE}"

(
  cd "${OUT_DIR}"
  shasum -a 256 "${DMG_NAME}" > "${DMG_NAME}.sha256"
  shasum -a 256 "${ZIP_NAME}" > "${ZIP_NAME}.sha256"
  shasum -a 256 "${EXT_ZIP_NAME}" > "${EXT_ZIP_NAME}.sha256"
  shasum -a 256 "${DMG_NAME}" "${ZIP_NAME}" "${EXT_ZIP_NAME}" > SHA256SUMS-mac.txt
)

GIT_COMMIT="$(git -C "${ROOT_DIR}" rev-parse --short HEAD 2>/dev/null || echo unknown)"
echo "==> Packaged macOS release artifacts (v${VERSION}, commit=${GIT_COMMIT}, platform=macos-${TARGET_MODE}):"
for artifact in "${DMG_NAME}" "${ZIP_NAME}" "${EXT_ZIP_NAME}"; do
  ARTIFACT_BYTES="$(wc -c < "${OUT_DIR}/${artifact}" | tr -d ' ')"
  ARTIFACT_MIB="$(node -e "process.stdout.write((${ARTIFACT_BYTES} / 1048576).toFixed(3))")"
  echo "    ${artifact}: ${ARTIFACT_BYTES} bytes / ${ARTIFACT_MIB} MiB"
done
ls -lh "${OUT_DIR}"
cat "${OUT_DIR}/SHA256SUMS-mac.txt"
echo "PACKAGE_MAC_OK (v${VERSION}, commit=${GIT_COMMIT}, platform=macos-${TARGET_MODE})"
