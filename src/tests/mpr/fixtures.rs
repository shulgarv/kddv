use super::*;

#[derive(Clone)]
pub(super) struct Synthetic {
    dimensions: [usize; 3],
    pub(super) spacing: [f64; 3],
    orientation: [f64; 6],
}

impl Synthetic {
    /// Linear HU phantom, physical spacing in column, row, slice order.
    pub(super) fn anisotropic(dimensions: [usize; 3]) -> Self {
        Self::standard(dimensions, [0.6, 0.8, 1.25])
    }

    pub(super) fn large() -> Self {
        Self::large_with_slices(341)
    }

    /// N12a rotation probes: one dense 512×512×{slices} volume, never two at once.
    pub(super) fn large_with_slices(slices: usize) -> Self {
        Self::anisotropic([512, 512, slices])
    }

    pub(super) fn large_554() -> Self {
        Self::large_with_slices(554)
    }

    pub(super) fn standard(dimensions: [usize; 3], spacing: [f64; 3]) -> Self {
        Self {
            dimensions,
            spacing,
            orientation: [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        }
    }

    pub(super) fn with_orientation(mut self, orientation: [f64; 6]) -> Self {
        self.orientation = orientation;
        self
    }

    pub(super) fn hu(&self, index: [usize; 3]) -> f64 {
        1000.0 + 100.0 * index[2] as f64 + 10.0 * index[1] as f64 + index[0] as f64 + 0.5
    }

    pub(super) fn columns(&self) -> usize {
        self.dimensions[0]
    }

    pub(super) fn rows(&self) -> usize {
        self.dimensions[1]
    }

    pub(super) fn slices(&self) -> usize {
        self.dimensions[2]
    }

    pub(super) fn frames(&self, reverse_instance: bool) -> Vec<FrameRef> {
        let normal = kddv_native::series::normal_from_orientation(self.orientation)
            .expect("valid orientation");
        (0..self.slices())
            .map(|z| {
                let position = [
                    normal[0] * z as f64 * self.spacing[2],
                    normal[1] * z as f64 * self.spacing[2],
                    normal[2] * z as f64 * self.spacing[2],
                ];
                let instance = if reverse_instance {
                    (self.slices() - z) as i64
                } else {
                    z as i64 + 1
                };
                self.frame_with_position(z, instance, position)
            })
            .collect()
    }

    pub(super) fn frame_with_position(
        &self,
        z: usize,
        instance: i64,
        position: [f64; 3],
    ) -> FrameRef {
        FrameRef {
            path: PathBuf::from(format!("f{z}.dcm")),
            source: FrameSource::File(PathBuf::from(format!("f{z}.dcm"))),
            sop_instance_uid: format!("sop.{z}"),
            instance_number: Some(instance),
            projection_mm: z as f64 * self.spacing[2],
            position,
            orientation: self.orientation,
            pixel_spacing: [self.spacing[1], self.spacing[0]],
            rows: self.rows(),
            columns: self.columns(),
        }
    }

    pub(super) fn series(&self, reverse_instance: bool) -> Series {
        Series {
            study_instance_uid: "study".into(),
            series_instance_uid: "series".into(),
            series_number: Some(1),
            frames: self.frames(reverse_instance),
            ..Series::default()
        }
    }

    pub(super) fn slice_hu(&self, z: usize) -> Vec<f64> {
        let mut hu = Vec::with_capacity(self.columns() * self.rows());
        for y in 0..self.rows() {
            for x in 0..self.columns() {
                hu.push(self.hu([x, y, z]));
            }
        }
        hu
    }

    pub(super) fn image(&self, z: usize, instance: i64) -> frame::Image {
        self.image_with_instance(z, Some(instance))
    }

    pub(super) fn image_with_instance(&self, z: usize, instance: Option<i64>) -> frame::Image {
        frame::Image::new(
            self.columns(),
            self.rows(),
            [self.spacing[1], self.spacing[0]],
            self.slice_hu(z),
        )
        .expect("valid image")
        .with_instance_number(instance)
    }

    pub(super) fn reader(&self) -> FrameReader {
        let synthetic = self.clone();
        Arc::new(move |frame: &FrameRef, _cancel: &CancelFlag| {
            let z = frame
                .path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| stem.strip_prefix('f'))
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            Ok(synthetic.image_with_instance(z, frame.instance_number))
        })
    }

    #[allow(dead_code)]
    pub(super) fn volume(&self, series: &Series) -> MprVolume {
        let geometry = VolumeGeometry::from_series(series).expect("geometry");
        let mut hu = Vec::with_capacity(self.columns() * self.rows() * self.slices());
        for z in 0..self.slices() {
            hu.extend(self.slice_hu(z));
        }
        MprVolume::new(geometry, hu).expect("volume")
    }
}

pub(super) fn sampled_image(z: usize, instance: Option<i64>) -> frame::Image {
    let mut hu = Vec::with_capacity(12);
    for row in 0..3 {
        for column in 0..4 {
            hu.push(1000.0 + z as f64 * 100.0 + row as f64 * 10.0 + column as f64);
        }
    }
    frame::Image::new(4, 3, [1.0, 1.0], hu)
        .expect("image")
        .with_instance_number(instance)
}
