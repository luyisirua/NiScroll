//! 平台无关的滚动动画核心，算法移植自 SmoothScroll (gblazex/smoothscroll)：
//!
//! * 每一次滚轮输入都会生成一个独立的动画片段（队列），所有片段在每一帧叠加输出，
//!   因此连续滚动时速度自然衔接，而不是被重新计算的衰减曲线“拉扯”。
//! * 片段在固定的“动画时长”内走完，位移曲线为 pulse：先以 `1 - e^-x` 加速（头部），
//!   再以指数衰减减速（尾部）。“尾头比”就是尾部时长与头部时长之比。
//! * 两次滚轮间隔小于“加速间隔”时放大步长：`factor = (1 + delta / elapsed) / 2`，
//!   上限为“最大加速倍数”。
//! * 方向反转时清空队列，立即响应。

/// Windows 的一格滚轮 = 120 单位。浏览器等应用一格约滚动 100px，所以 1px ≈ 1.2 单位。
#[allow(dead_code)]
pub(crate) const WHEEL_DELTA: f64 = 120.0;
#[allow(dead_code)]
pub(crate) const UNITS_PER_PX: f64 = WHEEL_DELTA / 100.0;

/// 活跃动画片段上限：自由飞轮高速输入时合并溢出片段，保证总位移精确且内存 O(1) 有界。
const MAX_SEGMENTS: usize = 64;
/// e^-1 常量，避免在每帧每段热路径上重复计算 (-1.0f64).exp()。
const INV_E: f64 = 0.36787944117144233;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Params {
    pub step_px: f64,
    pub animation_ms: f64,
    pub accel_delta_ms: f64,
    pub accel_max: f64,
    pub tail_head_ratio: f64,
    pub easing: bool,
}

impl Default for Params {
    fn default() -> Self {
        use crate::engine::defaults::*;
        Self {
            step_px: STEP_PX,
            animation_ms: ANIMATION_MS,
            accel_delta_ms: ACCEL_DELTA_MS,
            accel_max: ACCEL_MAX,
            tail_head_ratio: TAIL_HEAD_RATIO,
            easing: true,
        }
    }
}

#[inline]
fn pulse_raw(x: f64, scale: f64) -> f64 {
    let x = x * scale;
    if x < 1.0 {
        // 头部：速度 1 - e^-x 由 0 逐渐上升
        x - (1.0 - (-x).exp())
    } else {
        // 尾部：速度按 e^-x 衰减
        let expx = 1.0 - (-(x - 1.0)).exp();
        INV_E + expx * (1.0 - INV_E)
    }
}

/// SmoothScroll 的 pulse 缓动，归一化到 [0, 1]。
#[cfg_attr(not(test), allow(dead_code))]
#[inline]
pub(crate) fn pulse(x: f64, tail_head_ratio: f64) -> f64 {
    if x >= 1.0 {
        return 1.0;
    }
    if x <= 0.0 {
        return 0.0;
    }
    let scale = tail_head_ratio.max(0.0) + 1.0;
    pulse_raw(x, scale) / pulse_raw(1.0, scale)
}

#[derive(Clone, Copy, Debug)]
struct Segment {
    total: f64,
    done: f64,
    start_ms: f64,
}

#[derive(Debug, Default)]
pub(crate) struct Axis {
    queue: Vec<Segment>,
    direction: i8,
    last_input_ms: Option<f64>,
    carry: f64,
}

impl Axis {
    pub const DEFAULT: Axis = Axis { queue: Vec::new(), direction: 0, last_input_ms: None, carry: 0.0 };

    /// `notches`：带符号的滚轮格数（Windows 为 delta / 120）。使用默认 Windows 换算系数。
    #[allow(dead_code)]
    pub fn push(&mut self, notches: f64, now_ms: f64, p: &Params) {
        self.push_scaled(notches, now_ms, p, UNITS_PER_PX);
    }

    /// `units_per_px`：输出单位与像素的换算系数（Windows 为 1.2，macOS pixel 模式为 1.0）。
    pub fn push_scaled(&mut self, notches: f64, now_ms: f64, p: &Params, units_per_px: f64) {
        if notches == 0.0 || !notches.is_finite() {
            return;
        }
        let dir: i8 = if notches > 0.0 { 1 } else { -1 };
        if dir != self.direction {
            self.queue.clear();
            self.carry = 0.0;
            self.last_input_ms = None;
            self.direction = dir;
        }

        let mut amount = notches * p.step_px * units_per_px;

        if p.accel_max > 1.0 {
            if let Some(last) = self.last_input_ms {
                let elapsed = (now_ms - last).max(1.0);
                if elapsed < p.accel_delta_ms {
                    let factor = (1.0 + p.accel_delta_ms / elapsed) / 2.0;
                    if factor > 1.0 {
                        amount *= factor.min(p.accel_max);
                    }
                }
            }
        }
        self.last_input_ms = Some(now_ms);

        if self.queue.len() >= MAX_SEGMENTS {
            // 队列满时并入最新片段，维持总位移精确并避免堆无限扩张
            if let Some(last) = self.queue.last_mut() {
                last.total += amount;
                return;
            }
        }
        self.queue.push(Segment { total: amount, done: 0.0, start_ms: now_ms });
    }

    /// 推进到 `now_ms`，返回本帧应输出的整数滚轮单位。
    pub fn tick(&mut self, now_ms: f64, p: &Params) -> i32 {
        if self.queue.is_empty() {
            return 0;
        }
        let dur = p.animation_ms.max(1.0);
        let inv_dur = 1.0 / dur;
        // 将归一化分母外提到循环外：整帧只算一次 pulse_raw(1.0, scale)
        let scale = p.tail_head_ratio.max(0.0) + 1.0;
        let inv_norm = if p.easing { 1.0 / pulse_raw(1.0, scale) } else { 1.0 };

        let mut sum = 0.0;
        self.queue.retain_mut(|seg| {
            let elapsed = now_ms - seg.start_ms;
            if elapsed >= dur {
                sum += seg.total - seg.done;
                seg.done = seg.total;
                return false;
            }
            if elapsed <= 0.0 {
                return true;
            }
            let raw_t = elapsed * inv_dur;
            let pos = if p.easing { pulse_raw(raw_t, scale) * inv_norm } else { raw_t };
            let target = seg.total * pos;
            sum += target - seg.done;
            seg.done = target;
            true
        });

        self.carry += sum;
        let mut out = self.carry.trunc();
        self.carry -= out;
        if self.queue.is_empty() {
            // 动画结束：把不足 1 单位的余量四舍五入补齐，保证总位移精确
            out += self.carry.round();
            self.carry = 0.0;
        }
        out as i32
    }

    pub fn is_active(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn clear(&mut self) {
        self.queue.clear();
        self.carry = 0.0;
        self.last_input_ms = None;
        self.direction = 0;
    }
}

#[derive(Debug, Default)]
pub(crate) struct Scroller {
    pub vertical: Axis,
    pub horizontal: Axis,
}

impl Scroller {
    pub fn is_active(&self) -> bool {
        self.vertical.is_active() || self.horizontal.is_active()
    }

    pub fn clear(&mut self) {
        self.vertical.clear();
        self.horizontal.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(axis: &mut Axis, p: &Params, from: f64, to: f64, frame: f64) -> i64 {
        let mut t = from;
        let mut total = 0i64;
        while t <= to {
            total += axis.tick(t, p) as i64;
            t += frame;
        }
        total
    }

    #[test]
    fn pulse_is_monotonic_and_normalized() {
        for ratio in [0.0, 1.0, 3.0, 7.0] {
            let mut prev = 0.0;
            for i in 0..=1000 {
                let v = pulse(i as f64 / 1000.0, ratio);
                assert!(v + 1e-12 >= prev, "ratio {ratio} not monotonic");
                prev = v;
            }
            assert!((pulse(0.999_999, ratio) - 1.0).abs() < 1e-3);
        }
    }

    #[test]
    fn single_notch_exact_distance() {
        let p = Params { accel_max: 1.0, ..Params::default() };
        let mut a = Axis::default();
        a.push(1.0, 0.0, &p);
        let total = run(&mut a, &p, 0.0, 1000.0, 1000.0 / 144.0);
        assert_eq!(total, 120); // 100px * 1.2
        assert!(!a.is_active());
    }

    #[test]
    fn acceleration_applies_on_fast_input() {
        let p = Params::default();
        let mut a = Axis::default();
        a.push(-1.0, 0.0, &p);
        a.push(-1.0, 10.0, &p); // factor = (1 + 70/10)/2 = 4
        let total = run(&mut a, &p, 10.0, 2000.0, 7.0);
        assert_eq!(total, -(120 + 480));
    }

    #[test]
    fn direction_change_resets_queue() {
        let p = Params::default();
        let mut a = Axis::default();
        a.push(1.0, 0.0, &p);
        a.tick(50.0, &p);
        a.push(-1.0, 60.0, &p);
        let total = run(&mut a, &p, 60.0, 2000.0, 7.0);
        assert_eq!(total, -120);
    }

    #[test]
    fn bounded_queue_preserves_exact_total_distance() {
        let p = Params { accel_max: 1.0, animation_ms: 500.0, ..Params::default() };
        let mut a = Axis::default();
        for i in 0..100 {
            a.push(1.0, i as f64, &p);
        }
        assert!(a.queue.len() <= MAX_SEGMENTS);
        let total = run(&mut a, &p, 100.0, 1000.0, 1000.0 / 120.0);
        assert_eq!(total, 100 * 120);
        assert!(!a.is_active());
    }
}
