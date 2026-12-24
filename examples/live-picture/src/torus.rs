//! A shaded torus, drawn on the CPU by following a ray for every pixel.

type V3 = [f32; 3];

pub struct Scene {
    /// The radius of the ring's tube. The ring's own is 1.
    pub thickness: f32,
    /// From 0 to 1.
    pub hue: f32,
    yaw: f32,
    pitch: f32,
    distance: f32,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            thickness: 0.4,
            hue: 0.6,
            yaw: 0.6,
            pitch: 0.7,
            distance: 4.5,
        }
    }
}

impl Scene {
    pub fn orbit(&mut self, yaw: f32, pitch: f32) {
        self.yaw = (self.yaw + yaw) % std::f32::consts::TAU;
        self.pitch = (self.pitch + pitch).clamp(-1.5, 1.5);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.distance = (self.distance * factor).clamp(2.2, 12.);
    }

    /// RGBA, rows from the top.
    pub fn draw(&self, width: usize, height: usize) -> Vec<u8> {
        let mut pixels = vec![0; width * height * 4];
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        let rows = height.div_ceil(threads);
        std::thread::scope(|scope| {
            for (i, part) in pixels.chunks_mut(rows * width * 4).enumerate() {
                scope.spawn(move || {
                    for (y, row) in part.chunks_exact_mut(width * 4).enumerate() {
                        self.draw_row(row, i * rows + y, width, height);
                    }
                });
            }
        });
        pixels
    }

    fn draw_row(&self, row: &mut [u8], y: usize, width: usize, height: usize) {
        let ((sin_yaw, cos_yaw), (sin_pitch, cos_pitch)) =
            (self.yaw.sin_cos(), self.pitch.sin_cos());
        // The camera looks at the origin.
        let back = [cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw];
        let right = [cos_yaw, 0., -sin_yaw];
        let up = [-sin_pitch * sin_yaw, cos_pitch, -sin_pitch * cos_yaw];
        let eye = back.map(|c| c * self.distance);
        let light = normalize(add(
            add(scale(back, 0.6), scale(up, 0.8)),
            scale(right, -0.5),
        ));
        let v = (height as f32 / 2. - y as f32 - 0.5) / height as f32;
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let u = (x as f32 + 0.5 - width as f32 / 2.) / height as f32;
            let ray = add(add(scale(right, u), scale(up, v)), scale(back, -1.2));
            let color = match self.hit(eye, normalize(ray)) {
                Some(point) => self.shade(point, normalize(ray), light),
                None => {
                    let c = 0.09 + 0.05 * (v + 0.5);
                    [c, c, c * 1.35]
                }
            };
            for (byte, c) in pixel.iter_mut().zip(color) {
                *byte = (c.clamp(0., 1.) * 255.) as u8;
            }
            pixel[3] = 255;
        }
    }

    /// How far a point is from the surface.
    fn distance_to(&self, [x, y, z]: V3) -> f32 {
        let ring = (x * x + z * z).sqrt() - 1.;
        (ring * ring + y * y).sqrt() - self.thickness
    }

    /// Where a ray meets the surface.
    fn hit(&self, eye: V3, ray: V3) -> Option<V3> {
        // Only between the two points where it enters and leaves a sphere around the
        // ring.
        let radius = 1. + self.thickness;
        let closest = -dot(eye, ray);
        let inside = radius * radius - (dot(eye, eye) - closest * closest);
        if inside < 0. {
            return None;
        }
        let half = inside.sqrt();
        let (mut t, end) = ((closest - half).max(0.), closest + half);
        while t < end {
            let point = add(eye, scale(ray, t));
            let step = self.distance_to(point);
            if step < 0.001 {
                return Some(point);
            }
            t += step;
        }
        None
    }

    fn shade(&self, point: V3, ray: V3, light: V3) -> V3 {
        let [x, y, z] = point;
        let around = (x * x + z * z).sqrt();
        let normal = normalize([x * (1. - 1. / around), y, z * (1. - 1. / around)]);
        // Stripes show how it turns.
        let turn = z.atan2(x) + y.atan2(around - 1.);
        let hue = if (turn * 6. / std::f32::consts::PI).rem_euclid(2.) < 1. {
            self.hue
        } else {
            self.hue + 0.12
        };
        let base = [0., 2. / 3., 1. / 3.]
            .map(|shift| 0.55 + 0.4 * ((hue + shift) * std::f32::consts::TAU).cos());
        let diffuse = dot(normal, light).max(0.) * 0.85 + 0.15;
        let shine = dot(normal, normalize(add(light, scale(ray, -1.)))).max(0.);
        base.map(|c| c * diffuse + 0.5 * shine.powi(60))
    }
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V3, by: f32) -> V3 {
    a.map(|c| c * by)
}

fn normalize(a: V3) -> V3 {
    scale(a, 1. / dot(a, a).sqrt())
}
