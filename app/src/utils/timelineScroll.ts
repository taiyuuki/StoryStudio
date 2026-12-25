// 时间线「定位场景」的滚动计算 — 纯函数，不碰 DOM
//
// 虚拟列表的行高是「实测优先、估算兜底」：定位时目标行多半还没渲染过，
// 只能按估算摆一次；等新窗口渲染出来、实测高度写回后，再用第二个函数
// 按真实位置做增量校正。两条路径必须共用同一条对齐规则（居中 / 行首），
// 免得摆过去和校正回来各算各的。

/** 行首对齐时的 scrollTop，居中规则的公共部分：行比视野高就对齐行首
 *  （先看到标题，卡片的头部信息比正文重要），矮才是居中 */
function desiredScrollTop(rowTop: number, rowHeight: number, viewportHeight: number): number {
    if (rowHeight >= viewportHeight) return rowTop

    return rowTop - (viewportHeight - rowHeight) / 2
}

/** 把 scrollTop 夹回容器允许的范围：上限取 max(0, ·)，内容不够一屏时不给负值 */
function clampScrollTop(top: number, maxScrollTop: number): number {
    return Math.min(Math.max(0, top), Math.max(0, maxScrollTop))
}

/** 让指定行落到视野中央所需的 scrollTop（行顶边相对滚动内容顶边的位置
 *  = 包装层 padding-top + 之前各行高度之和）。结果夹在 [0, max(0, maxScrollTop)]，
 *  所以首行、末行自然贴边，不需要特判 */
export function centeredScrollTop(
    rowTop:          number,
    rowHeight:       number,
    viewportHeight:  number,
    maxScrollTop:    number,
): number {
    return clampScrollTop(desiredScrollTop(rowTop, rowHeight, viewportHeight), maxScrollTop)
}

/** 渲染后的校正增量：目标行此刻在视野里的实际偏移（行顶边相对容器顶边，
 *  在视野上方为负）与我们想要的偏移对不上时，应补加到 scrollTop 上的值。
 *  正好居中为 0；结果已按 maxScrollTop 夹好，施加后不会越界 */
export function centeringDelta(
    rowOffsetInViewport: number,
    rowHeight:           number,
    viewportHeight:      number,
    scrollTop:           number,
    maxScrollTop:        number,
): number {

    // 行此刻相对内容顶边的位置 = 视野内偏移 + 当前 scrollTop，回到同一条居中规则
    return centeredScrollTop(rowOffsetInViewport + scrollTop, rowHeight, viewportHeight, maxScrollTop) - scrollTop
}
