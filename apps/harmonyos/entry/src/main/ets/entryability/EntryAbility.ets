import { AbilityConstant, UIAbility, Want } from '@kit.AbilityKit';
import { window } from '@kit.ArkUI';

const SCHEME = 'vn.hitechcloud.vdb://';

export default class EntryAbility extends UIAbility {
  onCreate(want: Want, _: AbilityConstant.LaunchParam): void {
    this.receive(want);
  }

  onNewWant(want: Want, _: AbilityConstant.LaunchParam): void {
    this.receive(want);
  }

  onWindowStageCreate(stage: window.WindowStage): void {
    stage.loadContent('pages/Index');
  }

  /** Trình duyệt trả mã đăng nhập qua đường dẫn này; trang Index chuyển tiếp vào giao diện web. */
  private receive(want: Want): void {
    if (want.uri && want.uri.startsWith(SCHEME)) {
      AppStorage.setOrCreate<string>('deepLink', want.uri);
    }
  }
}
