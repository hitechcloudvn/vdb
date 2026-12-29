import { webview } from '@kit.ArkWeb';
import { common } from '@kit.AbilityKit';
import { BusinessError } from '@kit.BasicServicesKit';
import { hilog } from '@kit.PerformanceAnalysisKit';

// Giao diện đóng gói trong rawfile/web, phục vụ qua một origin https cố định để có localStorage,
// WebCrypto và CORS. Máy chủ phải có origin này trong VDB_APP_ORIGINS (đã có mặc định).
const ORIGIN = 'https://vdb-app.localhost';

const TYPES: Record<string, string> = {
  'html': 'text/html', 'js': 'text/javascript', 'css': 'text/css', 'svg': 'image/svg+xml',
  'woff2': 'font/woff2', 'woff': 'font/woff', 'png': 'image/png'
};
const CSP = "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'self' data:; " +
  "connect-src https: http://localhost:* http://127.0.0.1:*; frame-ancestors 'none'; base-uri 'none'";

/** Hai hàm mà web/src/native.ts gọi. */
class Bridge {
  private ctx: common.UIAbilityContext;

  constructor(ctx: common.UIAbilityContext) {
    this.ctx = ctx;
  }

  openUrl(url: string): void {
    if (!url.startsWith('https://') && !url.startsWith('http://')) {
      return;
    }
    this.ctx.openLink(url, { appLinkingOnly: false }).catch((e: BusinessError) => {
      hilog.error(0x0001, 'vDB', 'openLink %{public}d %{public}s', e.code, e.message);
    });
  }

  takeDeepLink(): string {
    const url = AppStorage.get<string>('deepLink') ?? '';
    AppStorage.setOrCreate<string>('deepLink', '');
    return url;
  }
}

@Entry
@Component
struct Index {
  @StorageLink('deepLink') @Watch('onDeepLink') deepLink: string = '';
  private web: webview.WebviewController = new webview.WebviewController();
  private ctx: common.UIAbilityContext = getContext(this) as common.UIAbilityContext;
  private bridge: Bridge = new Bridge(this.ctx);
  private loaded: boolean = false;

  onDeepLink(): void {
    if (!this.deepLink || !this.loaded) {
      return;
    }
    this.web.runJavaScript(`window.vdbDeepLink && window.vdbDeepLink(${JSON.stringify(this.deepLink)})`);
    this.deepLink = '';
  }

  onBackPress(): boolean {
    if (this.web.accessBackward()) {
      this.web.backward();
      return true;
    }
    return false;
  }

  private serve(url: string): WebResourceResponse | null {
    if (!url.startsWith(ORIGIN + '/')) {
      return null;
    }
    let path = url.substring(ORIGIN.length + 1).split('?')[0].split('#')[0];
    if (path === '') {
      path = 'index.html';
    }
    const res = new WebResourceResponse();
    res.setResponseEncoding('utf-8');
    try {
      const data = this.ctx.resourceManager.getRawFileContentSync('web/' + path);
      res.setResponseMimeType(TYPES[path.substring(path.lastIndexOf('.') + 1)] ?? 'application/octet-stream');
      res.setResponseHeader([{ headerKey: 'Content-Security-Policy', headerValue: CSP }]);
      res.setResponseCode(200);
      res.setReasonMessage('OK');
      res.setResponseData(data.buffer as ArrayBuffer);
    } catch (e) {
      res.setResponseMimeType('text/plain');
      res.setResponseCode(404);
      res.setReasonMessage('Not Found');
      res.setResponseData('');
    }
    return res;
  }

  build() {
    Column() {
      Web({ src: ORIGIN + '/', controller: this.web })
        .width('100%')
        .layoutWeight(1)
        .javaScriptAccess(true)
        .domStorageAccess(true)
        .fileAccess(false)
        .mixedMode(MixedMode.None)
        .darkMode(WebDarkMode.Auto)
        .javaScriptProxy({
          object: this.bridge,
          name: 'vdbHarmony',
          methodList: ['openUrl', 'takeDeepLink'],
          controller: this.web
        })
        .onInterceptRequest((e) => this.serve(e.request.getRequestUrl()))
        // Trang ngoài không được chạy trong cửa sổ có cầu nối.
        .onLoadIntercept((e) => !e.data.getRequestUrl().startsWith(ORIGIN + '/'))
        .onPageEnd(() => {
          this.loaded = true;
        })
    }
    .width('100%')
    .height('100%')
    .backgroundColor('#0B398C')
  }
}
