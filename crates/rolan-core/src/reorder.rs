//! 自绘拖拽排序的几何算法（PRD §5.1.3a，与 macOS 版 `ReorderGeometry` 同一套）。
//!
//! 不使用系统 OLE 拖放：跟手 + 让位 + 占位符全部自绘，因此需要一套纯函数的
//! “坐标 ↔ 下标”换算。所有坐标都是**逻辑像素（DIP）**，DPI 换算在外层完成。

/// 网格度量。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GridMetrics {
    /// 单元格宽（含内边距，不含间距）
    pub cell_width: f32,
    pub cell_height: f32,
    /// 单元格间距
    pub gap_x: f32,
    pub gap_y: f32,
    /// 内容区左上内边距
    pub padding_x: f32,
    pub padding_y: f32,
    /// 列数（横向布局）/ 行数（纵向布局）
    pub columns: usize,
}

impl GridMetrics {
    /// 由可用宽度推导列数（PRD §5.1.4 列数随窗口宽度自适应）。
    pub fn columns_for_width(
        available_width: f32,
        cell_width: f32,
        gap_x: f32,
        padding_x: f32,
    ) -> usize {
        let usable = available_width - padding_x * 2.0;
        if usable < cell_width || cell_width <= 0.0 {
            return 1;
        }
        // n 列占用 n*cell + (n-1)*gap
        let n = ((usable + gap_x) / (cell_width + gap_x)).floor() as isize;
        n.max(1) as usize
    }

    /// 自适应列数 + 剩余宽度摊回单元格（对齐 Swift `GridItem(.adaptive(min, max=min+stretch))`）。
    ///
    /// 列数按 `cell_min_w` 向下取整，再用剩余宽度把每个单元格加宽，上限
    /// `cell_min_w + max_stretch`。这是网格左右留白对称、单元格整齐的来源。
    pub fn justified(
        available_width: f32,
        cell_min_w: f32,
        cell_h: f32,
        gap: f32,
        padding: f32,
        max_stretch: f32,
    ) -> Self {
        let cell_min_w = cell_min_w.max(1.0);
        let gap = gap.max(0.0);
        let padding = padding.max(0.0);
        let max_stretch = max_stretch.max(0.0);
        let columns = Self::columns_for_width(available_width, cell_min_w, gap, padding);
        let usable = (available_width - padding * 2.0).max(cell_min_w);
        // n 列：n*cell + (n-1)*gap = usable  → cell = (usable - (n-1)*gap) / n
        let cell_w = if columns <= 1 {
            usable.min(cell_min_w + max_stretch).max(cell_min_w)
        } else {
            let raw = (usable - (columns - 1) as f32 * gap) / columns as f32;
            raw.clamp(cell_min_w, cell_min_w + max_stretch)
        };
        GridMetrics {
            cell_width: cell_w,
            cell_height: cell_h.max(1.0),
            gap_x: gap,
            gap_y: gap,
            padding_x: padding,
            padding_y: padding,
            columns,
        }
    }

    /// 列方向步距（cell + gap），用于对齐验证。
    pub fn stride_x(&self) -> f32 {
        self.cell_width + self.gap_x
    }

    /// 网格的总内容高度。
    pub fn content_height(&self, count: usize) -> f32 {
        if count == 0 {
            return self.padding_y * 2.0;
        }
        let rows = self.rows(count);
        self.padding_y * 2.0 + rows as f32 * self.cell_height + (rows - 1) as f32 * self.gap_y
    }

    pub fn rows(&self, count: usize) -> usize {
        let cols = self.columns.max(1);
        count.div_ceil(cols)
    }

    /// 第 `index` 个单元格的左上角坐标。
    pub fn cell_origin(&self, index: usize) -> (f32, f32) {
        let cols = self.columns.max(1);
        let col = index % cols;
        let row = index / cols;
        (
            self.padding_x + col as f32 * (self.cell_width + self.gap_x),
            self.padding_y + row as f32 * (self.cell_height + self.gap_y),
        )
    }

    /// 单元格中心。
    pub fn cell_center(&self, index: usize) -> (f32, f32) {
        let (x, y) = self.cell_origin(index);
        (x + self.cell_width / 2.0, y + self.cell_height / 2.0)
    }

    /// 命中测试：点落在哪个已存在的单元格上。超出范围返回 None。
    pub fn hit_test(&self, point: (f32, f32), count: usize) -> Option<usize> {
        if count == 0 {
            return None;
        }
        let cols = self.columns.max(1);
        let (px, py) = point;
        let stride_x = self.cell_width + self.gap_x;
        let stride_y = self.cell_height + self.gap_y;
        let rel_x = px - self.padding_x;
        let rel_y = py - self.padding_y;
        if rel_x < 0.0 || rel_y < 0.0 {
            return None;
        }
        let col = (rel_x / stride_x).floor() as usize;
        let row = (rel_y / stride_y).floor() as usize;
        if col >= cols {
            return None;
        }
        // 落在间距里不算命中
        if rel_x - col as f32 * stride_x > self.cell_width {
            return None;
        }
        if rel_y - row as f32 * stride_y > self.cell_height {
            return None;
        }
        let index = row * cols + col;
        (index < count).then_some(index)
    }

    /// 拖拽时的目标插入下标。
    ///
    /// 与 hit_test 不同：这里永远返回一个 `0..=count` 的合法插入位置，
    /// 落在单元格右半边则插到其后（这是“让位”动画跟手的关键）。
    pub fn insertion_index(&self, point: (f32, f32), count: usize) -> usize {
        if count == 0 {
            return 0;
        }
        let cols = self.columns.max(1);
        let stride_x = self.cell_width + self.gap_x;
        let stride_y = self.cell_height + self.gap_y;
        let rel_x = (point.0 - self.padding_x).max(0.0);
        let rel_y = (point.1 - self.padding_y).max(0.0);

        let rows = self.rows(count);
        let row = ((rel_y / stride_y).floor() as usize).min(rows.saturating_sub(1));
        let col_f = rel_x / stride_x;
        let col = col_f.floor() as usize;
        let within = col_f - col as f32;
        // 单元格宽度占 stride 的比例，用于判断左/右半边
        let half = (self.cell_width / stride_x) / 2.0;
        let mut index = row * cols + col.min(cols - 1);
        if col >= cols {
            index = row * cols + cols; // 落在行尾右侧
        } else if within > half {
            index += 1;
        }
        index.min(count)
    }

    /// 一次拖拽排序会话中，其它单元格应该显示在哪个“视觉下标”。
    ///
    /// `from` 为被拖动项原下标，`to` 为当前插入下标（`0..=count`）。
    /// 返回长度为 count 的数组：`visual[i]` = 第 i 个数据项当前应绘制的槽位。
    pub fn displaced_slots(count: usize, from: usize, to: usize) -> Vec<usize> {
        let mut visual: Vec<usize> = (0..count).collect();
        if count == 0 || from >= count {
            return visual;
        }
        let target = normalize_target(count, from, to);
        if target == from {
            return visual;
        }
        if target > from {
            // from 之后到 target 的项整体前移一格
            for (i, slot) in visual.iter_mut().enumerate() {
                if i == from {
                    *slot = target;
                } else if i > from && i <= target {
                    *slot = i - 1;
                }
            }
        } else {
            for (i, slot) in visual.iter_mut().enumerate() {
                if i == from {
                    *slot = target;
                } else if i >= target && i < from {
                    *slot = i + 1;
                }
            }
        }
        visual
    }

    /// 占位符（拖动项让出的空槽）应绘制在哪个槽位。
    pub fn placeholder_slot(count: usize, from: usize, to: usize) -> usize {
        normalize_target(count, from, to)
    }
}

/// 把 `0..=count` 的插入下标折算成移动后的实际下标 `0..count`。
pub fn normalize_target(count: usize, from: usize, to: usize) -> usize {
    if count == 0 {
        return 0;
    }
    let to = to.min(count);
    // 插入点在自身之后时，移除自身会让下标左移一位
    let target = if to > from { to - 1 } else { to };
    target.min(count - 1)
}

/// 对切片执行一次移动（`from` → 插入下标 `to`）。
pub fn apply_move<T>(items: &mut Vec<T>, from: usize, to: usize) -> bool {
    let count = items.len();
    if from >= count {
        return false;
    }
    let target = normalize_target(count, from, to);
    if target == from {
        return false;
    }
    let item = items.remove(from);
    items.insert(target, item);
    true
}

/// 批量移动（框选 / Ctrl 多选后整体拖动，PRD §5.1.3c）。
///
/// `selection` 为要移动的下标集合，移动后它们保持原有相对顺序，
/// 整体插入到 `to` 指定的位置。
pub fn apply_move_many<T>(items: &mut Vec<T>, selection: &[usize], to: usize) -> bool {
    let count = items.len();
    let mut sel: Vec<usize> = selection
        .iter()
        .copied()
        .filter(|i| *i < count)
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .collect();
    if sel.is_empty() {
        return false;
    }
    sel.sort_unstable();
    // 插入点之前被移走的数量决定最终落点
    let removed_before = sel.iter().filter(|i| **i < to).count();
    let target = to.min(count).saturating_sub(removed_before);

    let mut moved = Vec::with_capacity(sel.len());
    for idx in sel.iter().rev() {
        moved.push(items.remove(*idx));
    }
    moved.reverse();
    let target = target.min(items.len());
    for (offset, item) in moved.into_iter().enumerate() {
        items.insert(target + offset, item);
    }
    true
}

/// 框选矩形（起点 + 当前点）覆盖到的下标集合（PRD §5.1.3c）。
pub fn marquee_selection(
    metrics: &GridMetrics,
    start: (f32, f32),
    current: (f32, f32),
    count: usize,
) -> Vec<usize> {
    let (x0, x1) = min_max(start.0, current.0);
    let (y0, y1) = min_max(start.1, current.1);
    (0..count)
        .filter(|i| {
            let (cx, cy) = metrics.cell_origin(*i);
            let intersects_x = cx < x1 && cx + metrics.cell_width > x0;
            let intersects_y = cy < y1 && cy + metrics.cell_height > y0;
            intersects_x && intersects_y
        })
        .collect()
}

fn min_max(a: f32, b: f32) -> (f32, f32) {
    if a <= b { (a, b) } else { (b, a) }
}

/// 中间截断：按 Unicode 标量字符预算保留首尾，中间用省略号。
///
/// GPUI 无系统文本测量，标签只能按字符预算估算。
/// 例：`middle_truncate("Beyond Compare", 10)` → `"Beyo…mpare"`。
pub fn middle_truncate(name: &str, budget: usize) -> String {
    if budget == 0 {
        return String::new();
    }
    let chars: Vec<char> = name.chars().collect();
    let len = chars.len();
    if len <= budget {
        return name.to_string();
    }
    // 至少要能放一个省略号
    if budget == 1 {
        return "…".to_string();
    }
    // 首尾均分剩余额度；奇数时尾部多 1（"Beyond Compare"/10 → "Beyo…mpare"）
    let keep = budget - 1;
    let head = keep / 2;
    let tail = keep - head;
    let mut out = String::with_capacity(budget);
    out.extend(chars.iter().take(head));
    out.push('…');
    out.extend(chars.iter().skip(len - tail));
    out
}

/// 排序修饰键是否按住（mac = ⌘/platform，Windows = Alt）。
///
/// `is_mac` 由 UI 层用 `cfg!(target_os = "macos")` 传入，core 不绑平台。
pub fn reorder_modifier_held(alt: bool, platform: bool, is_mac: bool) -> bool {
    if is_mac {
        platform
    } else {
        alt
    }
}

/// 多选修饰键是否按住（mac = ⌘/platform，Windows = Ctrl）。
pub fn multi_select_held(control: bool, platform: bool, is_mac: bool) -> bool {
    if is_mac {
        platform
    } else {
        control
    }
}

/// 组签矩形命中（窗口坐标，与拖拽 cursor 同一坐标系）。
///
/// `tabs` 为 `(group_id, x, y, w, h)`；命中多个时返回最后匹配（上层覆盖）。
pub fn hit_test_tabs<'a, T: ?Sized>(
    point: (f32, f32),
    tabs: impl IntoIterator<Item = (&'a T, f32, f32, f32, f32)>,
) -> Option<&'a T> {
    let (px, py) = point;
    let mut hit = None;
    for (id, x, y, w, h) in tabs {
        if px >= x && px < x + w && py >= y && py < y + h {
            hit = Some(id);
        }
    }
    hit
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(columns: usize) -> GridMetrics {
        GridMetrics {
            cell_width: 80.0,
            cell_height: 88.0,
            gap_x: 8.0,
            gap_y: 8.0,
            padding_x: 12.0,
            padding_y: 12.0,
            columns,
        }
    }

    #[test]
    fn columns_adapt_to_width() {
        // 720 宽面板：可用 696，8 列占 8*80 + 7*8 = 696，正好放下
        assert_eq!(GridMetrics::columns_for_width(720.0, 80.0, 8.0, 12.0), 8);
        assert_eq!(GridMetrics::columns_for_width(719.0, 80.0, 8.0, 12.0), 7);
        assert_eq!(GridMetrics::columns_for_width(420.0, 80.0, 8.0, 12.0), 4);
        assert_eq!(GridMetrics::columns_for_width(100.0, 80.0, 8.0, 12.0), 1);
        assert_eq!(GridMetrics::columns_for_width(10.0, 80.0, 8.0, 12.0), 1);
    }

    #[test]
    fn cell_origins_follow_row_major_order() {
        let m = metrics(4);
        assert_eq!(m.cell_origin(0), (12.0, 12.0));
        assert_eq!(m.cell_origin(1), (100.0, 12.0));
        assert_eq!(m.cell_origin(3), (276.0, 12.0));
        assert_eq!(m.cell_origin(4), (12.0, 108.0));
        assert_eq!(m.rows(9), 3);
        assert_eq!(m.rows(0), 0);
        assert_eq!(m.content_height(0), 24.0);
    }

    #[test]
    fn hit_test_matches_cell_bounds_and_rejects_gaps() {
        let m = metrics(4);
        assert_eq!(m.hit_test((20.0, 20.0), 8), Some(0));
        assert_eq!(m.hit_test((105.0, 20.0), 8), Some(1));
        // 间距里
        assert_eq!(m.hit_test((95.0, 20.0), 8), None);
        // 超出列数
        assert_eq!(m.hit_test((600.0, 20.0), 8), None);
        // 超出项目数
        assert_eq!(m.hit_test((20.0, 108.0), 4), None);
        assert_eq!(m.hit_test((20.0, 20.0), 0), None);
        assert_eq!(m.hit_test((-5.0, 20.0), 8), None);
    }

    #[test]
    fn insertion_index_uses_cell_midpoint() {
        let m = metrics(4);
        // 第 0 格左半 → 插到 0
        assert_eq!(m.insertion_index((20.0, 20.0), 8), 0);
        // 第 0 格右半 → 插到 1
        assert_eq!(m.insertion_index((80.0, 20.0), 8), 1);
        // 第 1 格左半 → 插到 1
        assert_eq!(m.insertion_index((105.0, 20.0), 8), 1);
        // 第二行第 0 格左半 → 插到 4
        assert_eq!(m.insertion_index((20.0, 120.0), 8), 4);
        // 永远在合法范围内
        assert_eq!(m.insertion_index((9999.0, 9999.0), 8), 8);
        assert_eq!(m.insertion_index((0.0, 0.0), 0), 0);
    }

    #[test]
    fn normalize_target_accounts_for_self_removal() {
        assert_eq!(normalize_target(5, 0, 0), 0);
        assert_eq!(normalize_target(5, 0, 1), 0, "插到自己后面等于没动");
        assert_eq!(normalize_target(5, 0, 3), 2);
        assert_eq!(normalize_target(5, 3, 0), 0);
        assert_eq!(normalize_target(5, 3, 5), 4);
        assert_eq!(normalize_target(0, 0, 0), 0);
    }

    #[test]
    fn apply_move_forward_and_backward() {
        let mut v = vec!['a', 'b', 'c', 'd', 'e'];
        assert!(apply_move(&mut v, 0, 3));
        assert_eq!(v, vec!['b', 'c', 'a', 'd', 'e']);
        assert!(apply_move(&mut v, 2, 0));
        assert_eq!(v, vec!['a', 'b', 'c', 'd', 'e']);
        assert!(!apply_move(&mut v, 1, 1), "原地不动应返回 false");
        assert!(!apply_move(&mut v, 1, 2), "插到自己后面也是原地");
        assert!(!apply_move(&mut v, 99, 0));
    }

    #[test]
    fn apply_move_to_end() {
        let mut v = vec![1, 2, 3];
        assert!(apply_move(&mut v, 0, 3));
        assert_eq!(v, vec![2, 3, 1]);
    }

    #[test]
    fn displaced_slots_shift_neighbours_forward() {
        // a 从 0 拖到 3（插入下标 3 → 实际落点 2）
        let visual = GridMetrics::displaced_slots(5, 0, 3);
        assert_eq!(visual, vec![2, 0, 1, 3, 4]);
        // 反向：d 从 3 拖到 1
        let visual = GridMetrics::displaced_slots(5, 3, 1);
        assert_eq!(visual, vec![0, 2, 3, 1, 4]);
        // 原地
        assert_eq!(GridMetrics::displaced_slots(5, 2, 2), vec![0, 1, 2, 3, 4]);
        assert_eq!(GridMetrics::displaced_slots(0, 0, 0), Vec::<usize>::new());
    }

    #[test]
    fn displaced_slots_is_a_permutation() {
        for count in 1..8usize {
            for from in 0..count {
                for to in 0..=count {
                    let visual = GridMetrics::displaced_slots(count, from, to);
                    let mut sorted = visual.clone();
                    sorted.sort_unstable();
                    assert_eq!(
                        sorted,
                        (0..count).collect::<Vec<_>>(),
                        "count={count} from={from} to={to} 不是排列：{visual:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn displaced_slots_agrees_with_apply_move() {
        // 视觉槽位必须与真正提交后的顺序一致
        for count in 1..7usize {
            for from in 0..count {
                for to in 0..=count {
                    let mut data: Vec<usize> = (0..count).collect();
                    apply_move(&mut data, from, to);
                    let visual = GridMetrics::displaced_slots(count, from, to);
                    // data[slot] == 原下标；visual[原下标] == slot
                    for (slot, orig) in data.iter().enumerate() {
                        assert_eq!(
                            visual[*orig], slot,
                            "count={count} from={from} to={to} visual={visual:?} data={data:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn placeholder_sits_at_normalized_target() {
        assert_eq!(GridMetrics::placeholder_slot(5, 0, 3), 2);
        assert_eq!(GridMetrics::placeholder_slot(5, 4, 0), 0);
    }

    #[test]
    fn batch_move_keeps_relative_order() {
        let mut v = vec!['a', 'b', 'c', 'd', 'e', 'f'];
        assert!(apply_move_many(&mut v, &[0, 2], 4));
        // a, c 整体插到原 d 之后
        assert_eq!(v, vec!['b', 'd', 'a', 'c', 'e', 'f']);

        let mut v = vec![1, 2, 3, 4, 5];
        assert!(apply_move_many(&mut v, &[3, 4], 0));
        assert_eq!(v, vec![4, 5, 1, 2, 3]);

        let mut v = vec![1, 2, 3];
        assert!(!apply_move_many(&mut v, &[], 0));
        assert!(!apply_move_many(&mut v, &[99], 0));
    }

    #[test]
    fn batch_move_to_end() {
        let mut v = vec!['a', 'b', 'c', 'd'];
        assert!(apply_move_many(&mut v, &[0, 1], 4));
        assert_eq!(v, vec!['c', 'd', 'a', 'b']);
    }

    #[test]
    fn marquee_selects_intersecting_cells() {
        let m = metrics(4);
        // 覆盖第一行前两格
        let sel = marquee_selection(&m, (10.0, 10.0), (150.0, 60.0), 8);
        assert_eq!(sel, vec![0, 1]);
        // 覆盖跨两行
        let sel = marquee_selection(&m, (10.0, 10.0), (150.0, 150.0), 8);
        assert_eq!(sel, vec![0, 1, 4, 5]);
        // 反向拖也一样
        let sel = marquee_selection(&m, (150.0, 150.0), (10.0, 10.0), 8);
        assert_eq!(sel, vec![0, 1, 4, 5]);
        // 空框
        assert!(marquee_selection(&m, (0.0, 0.0), (0.0, 0.0), 8).is_empty());
    }

    #[test]
    fn justified_matches_retina_screenshot_stride() {
        // 772pt 窗口，pad=14 → usable 744；中号 below cell_min=82, gap=10
        // floor((744+10)/(82+10)) = 8；步距 (744+10)/8 = 94.25
        let m = GridMetrics::justified(772.0, 82.0, 88.0, 10.0, 14.0, 24.0);
        assert_eq!(m.columns, 8);
        let stride = m.stride_x();
        assert!(
            (stride - 94.25).abs() < 0.1,
            "stride={stride}, cell={}, gap={}",
            m.cell_width,
            m.gap_x
        );
        let used = m.columns as f32 * m.cell_width + (m.columns - 1) as f32 * m.gap_x;
        assert!(used <= 744.0 + 0.01, "overflow: used={used}");
    }

    #[test]
    fn justified_never_overflows_and_respects_max_stretch() {
        let m = GridMetrics::justified(420.0, 82.0, 88.0, 10.0, 14.0, 24.0);
        assert!(m.columns >= 1);
        let usable = 420.0 - 28.0;
        let used = m.columns as f32 * m.cell_width + (m.columns.saturating_sub(1)) as f32 * m.gap_x;
        assert!(used <= usable + 0.01, "used={used} usable={usable}");
        assert!(m.cell_width <= 82.0 + 24.0 + 0.01);
        assert!(m.cell_width >= 82.0 - 0.01);

        // 列数较少但有余量时，摊宽到 cell_min + max_stretch
        // 2 列上限：usable < 3*82+2*10=266 → available < 294
        let wide = GridMetrics::justified(293.0, 82.0, 88.0, 10.0, 14.0, 24.0);
        assert_eq!(wide.columns, 2);
        assert!((wide.cell_width - 106.0).abs() < 0.01);
    }

    #[test]
    fn justified_hit_test_agrees_with_cell_origin() {
        let m = GridMetrics::justified(772.0, 82.0, 88.0, 10.0, 14.0, 24.0);
        for i in 0..16 {
            let (x, y) = m.cell_origin(i);
            let center = (x + m.cell_width / 2.0, y + m.cell_height / 2.0);
            assert_eq!(m.hit_test(center, 16), Some(i));
        }
    }

    #[test]
    fn middle_truncate_keeps_head_and_tail() {
        assert_eq!(middle_truncate("short", 10), "short");
        assert_eq!(middle_truncate("Beyond Compare", 10), "Beyo…mpare");
        assert_eq!(middle_truncate("ABC", 3), "ABC");
        assert_eq!(middle_truncate("ABCD", 3), "A…D");
        assert_eq!(middle_truncate("你好世界测试", 5).chars().count(), 5);
        assert!(middle_truncate("你好世界测试", 5).contains('…'));
        assert_eq!(middle_truncate("", 5), "");
        assert_eq!(middle_truncate("x", 1), "x");
    }

    #[test]
    fn reorder_modifier_platform_strategy() {
        // mac：只认 platform（⌘）
        assert!(reorder_modifier_held(false, true, true));
        assert!(!reorder_modifier_held(true, false, true));
        assert!(!reorder_modifier_held(false, false, true));
        // win：只认 alt
        assert!(reorder_modifier_held(true, false, false));
        assert!(!reorder_modifier_held(false, true, false));
        assert!(!reorder_modifier_held(false, false, false));
    }

    #[test]
    fn multi_select_platform_strategy() {
        assert!(multi_select_held(false, true, true));
        assert!(!multi_select_held(true, false, true));
        assert!(multi_select_held(true, false, false));
        assert!(!multi_select_held(false, true, false));
    }

    #[test]
    fn tab_hit_test_finds_containing_rect() {
        let a = "g1".to_string();
        let b = "g2".to_string();
        let tabs = [(&a, 0.0_f32, 0.0, 40.0, 24.0), (&b, 50.0, 0.0, 40.0, 24.0)];
        assert_eq!(
            hit_test_tabs((10.0, 10.0), tabs.iter().copied()),
            Some(&a)
        );
        assert_eq!(
            hit_test_tabs((60.0, 5.0), tabs.iter().copied()),
            Some(&b)
        );
        assert_eq!(
            hit_test_tabs((45.0, 5.0), tabs.iter().copied()),
            None::<&String>
        );
    }
}
