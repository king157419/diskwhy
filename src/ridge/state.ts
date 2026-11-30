// 山脊视图跨组件 / 跨挂载的小状态（首页每次进出都会重新挂载 RidgeView）。
import { ref } from "vue";

/** WebGL 建不起来（或上下文丢了）：主题 D 的首页退回原来的容量柱，这次运行里不再重试 */
export const glBroken = ref(false);

/** 上一次「升起」过的数据签名：回到首页、数据没变时不再升起；扫描中清空，扫完一定升起一次 */
export const ridgeMemo = { risenSig: "", flat: false };
