"""Create synthetic browser regression inputs, without copying patient data."""
import importlib.util
import io
import shutil
import struct
import sys
from pathlib import Path

import pydicom
from pydicom.uid import UID

root = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(root))
spec = importlib.util.spec_from_file_location('fixtures', root / 'test-local-metadata.py')
assert spec and spec.loader
fixtures = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixtures)
target = Path(sys.argv[1])
for name in ('directory', 'charset', 'mixed', 'invalid', 'directory-only', 'mpr', 'mpr-slab',
            'mpr-superior', 'mpr-inferior', 'two-series', 'two-dates', 'two-dates-grid',
            'sync-two-dates', 'service-series'):
    (target / name).mkdir(parents=True, exist_ok=True)
for instance in range(1, 4):
    (target / 'directory' / f'ct-{instance}.dcm').write_bytes(fixtures.image_bytes(instance=instance))
    (target / 'charset' / f'ct-{instance}.dcm').write_bytes(fixtures.image_bytes(['ISO 2022 IR 100', 'ISO 2022 IR 144'], instance))
for instance in range(1, 65):
    (target / 'mpr' / f'ct-{instance:03d}.dcm').write_bytes(fixtures.image_bytes(instance=instance))
    slab = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=instance)))
    # Off-plane bright sphere: a thick MIP reveals pixels absent from each
    # central thin slice, allowing the browser test to verify real rendering.
    slab.PixelData = struct.pack('<4096H', *[
        1524 if (x - 38)**2 + (y - 38)**2 + (instance - 38)**2 < 9 else
        1064 if (x - 32)**2 + (y - 32)**2 < 576 else 24
        for y in range(64) for x in range(64)])
    slab.save_as(target / 'mpr-slab' / f'ct-{instance:03d}.dcm')
    # Intensity increases towards the head, independently of the stored IOP.
    # Both sign conventions must put the brighter end at the top in F7.
    for folder, iop, position in (
            ('mpr-superior', [1, 0, 0, 0, 1, 0], [5, -11, 1.25 * instance]),
            ('mpr-inferior', [0, 1, 0, 0.8, 0, 0.6], [5 - 0.75 * instance, -11, instance])):
        ramp = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=instance)))
        ramp.ImageOrientationPatient = iop
        ramp.ImagePositionPatient = position
        ramp.PixelSpacing = [0.8, 0.6]
        ramp.SliceThickness = 1.25
        ramp.PixelData = struct.pack('<4096H', *[920 + 5 * instance + x // 8 + y // 8
                                               for y in range(64) for x in range(64)])
        ramp.save_as(target / folder / f'ct-{instance:03d}.dcm')
    (target / 'two-series' / f'ct-{instance:03d}.dcm').write_bytes(fixtures.image_bytes(instance=instance))
    second = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=instance)))
    second.SeriesInstanceUID += '.2'
    second.SOPInstanceUID += '.2'
    second.file_meta.MediaStorageSOPInstanceUID = second.SOPInstanceUID
    second.SeriesNumber = 2
    second.SeriesDescription = 'Synthetic second series'
    second.save_as(target / 'two-series' / f'second-{instance:03d}.dcm')
# Two studies with different dates and known HU values for the multi-source
# catalog acceptance: older 2 frames, newer 3 frames, both numbered series 1.
for name, suffix, date, description, thickness, base, count in (
        ('older', '.10', '20240115', 'Synthetic older study', 2.0, 1200, 2),
        ('newer', '.11', '20240220', 'Synthetic newer study', 3.0, 2200, 3)):
    study_uid = f'1.2.826.0.1.3680043.10.543.9{suffix}'
    series_uid = study_uid + '.1'
    for instance in range(1, count + 1):
        study = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=instance)))
        study.StudyInstanceUID = study_uid
        study.SeriesInstanceUID = series_uid
        study.FrameOfReferenceUID = study_uid + '.2'
        study.StudyDate = date
        study.SeriesNumber = 1
        study.SeriesDescription = description
        study.SliceThickness = thickness
        study.InstanceNumber = instance
        sop = f'{series_uid}.{instance}'
        study.SOPInstanceUID = sop
        study.file_meta.MediaStorageSOPInstanceUID = UID(sop)
        value = base + 10 * instance
        study.PixelData = struct.pack('<4096H', *([value] * 4096))
        study.save_as(target / 'two-dates' / f'{name}-{instance:02d}.dcm')
# N14g grid acceptance: two dates x two distinguishable series, same numbers
# 1/2 in both studies, one missing description and one missing thickness.
# Stored values yield known HU 186/286/1186/1286 on frame 1 after intercept -1024.
for study_name, suffix, date, specs in (
        ('older', '.20', '20240115', (
            ('one', 1, 'Synthetic grid older one', 2.0, 1200, 2),
            ('two', 2, None, 1.5, 1300, 3),
        )),
        ('newer', '.21', '20240220', (
            ('one', 1, 'Synthetic grid newer one', 3.0, 2200, 2),
            ('two', 2, 'Synthetic grid newer two', None, 2300, 3),
        ))):
    study_uid = f'1.2.826.0.1.3680043.10.543.9{suffix}'
    for tag, number, description, thickness, base, count in specs:
        series_uid = study_uid + f'.{number}'
        for instance in range(1, count + 1):
            grid = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=instance)))
            grid.StudyInstanceUID = study_uid
            grid.SeriesInstanceUID = series_uid
            grid.FrameOfReferenceUID = study_uid + '.99'
            grid.StudyDate = date
            grid.SeriesNumber = number
            if description is None:
                del grid.SeriesDescription
            else:
                grid.SeriesDescription = description
            if thickness is None:
                del grid.SliceThickness
            else:
                grid.SliceThickness = thickness
            grid.InstanceNumber = instance
            sop = f'{series_uid}.{instance}'
            grid.SOPInstanceUID = sop
            grid.file_meta.MediaStorageSOPInstanceUID = UID(sop)
            value = base + 10 * instance
            grid.PixelData = struct.pack('<4096H', *([value] * 4096))
            grid.save_as(target / 'two-dates-grid' / f'{study_name}-{tag}-{instance:02d}.dcm')
# N15a sync reference: two dates x two series, small uniform frames. Background
# HU = 1000 * series_id + zero-based frame index; only the reference frame has
# a 9-pixel cross (center and ±2 along both axes) with HU 5000. All four series
# share the LPS landmark (12, -8, 0) mm at different pixels, frames and origins.
sync_landmark = (12.0, -8.0, 0.0)
# The automatic HU codes saturate the default 400/40 display window.
# For the manual viewer only, keep the geometry but make motion visible.
manual_sync = sys.argv[2:] == ['--manual-sync']
sync_cross_hu = 220 if manual_sync else 5000
for study_name, suffix, date, specs in (
        ('older', '.30', '20240115', (
            ('one', 1, 'Synthetic sync older one', 1, 16, 16, [1.0, 1.0], (10, 5), 4, 1.25, 9),
            ('two', 2, 'Synthetic sync older two', 2, 24, 16, [1.5, 1.25], (6, 11), 3, 2.0, 7),
        )),
        ('newer', '.31', '20240220', (
            ('one', 1, 'Synthetic sync newer one', 3, 20, 20, [0.8, 1.2], (13, 7), 5, 1.5, 11),
            ('two', 2, 'Synthetic sync newer two', 4, 16, 20, [1.25, 0.75], (4, 14), 1, 2.5, 3),
        ))):
    study_uid = f'1.2.826.0.1.3680043.10.543.9{suffix}'
    for tag, number, description, series_id, columns, rows, spacing, pixel, ref, step, count in specs:
        series_uid = study_uid + f'.{number}'
        col, row = pixel
        row_spacing, col_spacing = spacing
        origin = [round(sync_landmark[0] - col * col_spacing, 6),
                  round(sync_landmark[1] - row * row_spacing, 6),
                  round(sync_landmark[2] - ref * step, 6)]
        for index in range(count):
            sync = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=index + 1)))
            sync.StudyInstanceUID = study_uid
            sync.SeriesInstanceUID = series_uid
            sync.FrameOfReferenceUID = series_uid + '.99'
            sync.StudyDate = date
            sync.SeriesNumber = number
            sync.SeriesDescription = description
            sync.SliceThickness = step
            sync.InstanceNumber = index + 1
            sync.Rows = rows
            sync.Columns = columns
            sync.PixelSpacing = spacing
            sync.ImageOrientationPatient = [1, 0, 0, 0, 1, 0]
            sync.ImagePositionPatient = [origin[0], origin[1], round(origin[2] + index * step, 6)]
            sop = f'{series_uid}.{index + 1}'
            sync.SOPInstanceUID = sop
            sync.file_meta.MediaStorageSOPInstanceUID = UID(sop)
            background_hu = 24 * (index - ref) if manual_sync else 1000 * series_id + index
            background = 1024 + background_hu
            cross = 1024 + sync_cross_hu
            pixels = []
            for y in range(rows):
                for x in range(columns):
                    on_cross = index == ref and (
                        (x == col and abs(y - row) <= 2) or (y == row and abs(x - col) <= 2))
                    pixels.append(cross if on_cross else background)
            sync.PixelData = struct.pack(f'<{columns * rows}H', *pixels)
            sync.save_as(target / 'sync-two-dates' / f'{study_name}-{tag}-{index + 1:02d}.dcm')
(target / 'directory' / 'DICOMDIR').write_bytes(fixtures.directory_bytes())
(target / 'directory-only' / 'DICOMDIR').write_bytes(fixtures.directory_bytes())
(target / 'invalid' / 'invalid.dcm').write_bytes(b'not DICOM')
(target / 'mixed' / 'ct.dcm').write_bytes(fixtures.image_bytes())
(target / 'mixed' / 'invalid.dcm').write_bytes(b'not DICOM')
# Service series next to one readable series: a topogram, a dose report and four
# images. The rail hides the first two by default (F6 shows them) and Shift+< /
# Shift+> must skip them, which is what the browser test checks.
service = target / 'service-series'
for instance in range(1, 5):
    readable = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=instance)))
    readable.SeriesInstanceUID += '.3'
    readable.SOPInstanceUID += '.3'
    readable.file_meta.MediaStorageSOPInstanceUID = readable.SOPInstanceUID
    readable.SeriesNumber = 3
    readable.SeriesDescription = 'Synthetic readable series'
    readable.save_as(service / f'ct-{instance}.dcm')
for name, series, number, description, image_type, instances in [
        ('scout', 2, 2, 'surview', ['ORIGINAL', 'PRIMARY', 'LOCALIZER'], 2),
        ('dose', 4, 10001, 'Dose Info', ['DERIVED', 'SECONDARY', 'DOSE_INFO'], 1)]:
    for instance in range(1, instances + 1):
        image = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=instance)))
        image.SeriesInstanceUID += f'.{series}'
        image.SOPInstanceUID += f'.{series}.{instance}'
        image.file_meta.MediaStorageSOPInstanceUID = image.SOPInstanceUID
        image.SeriesNumber = number
        image.SeriesDescription = description
        image.ImageType = image_type
        image.save_as(service / f'{name}-{instance}.dcm')
# Export sidecars must not produce incomplete-study alerts. Damaged images must.
for name, extra in [('companion', {}), ('companion-damaged', {'damaged.dcm': bytes(256)}),
                    ('companion-unknown', {'other.famed': b'not DICOM'})]:
    folder = target / name
    folder.mkdir(exist_ok=True)
    (folder / 'ct.dcm').write_bytes(fixtures.image_bytes())
    (folder / 'info.famed').write_bytes(b'https://example.invalid/export-sidecar')
    for filename, content in extra.items():
        (folder / filename).write_bytes(content)
# A crowded rail, variable/missing thickness and long descriptions; synthetic only.
rail = target / 'series-rail'
rail.mkdir(exist_ok=True)
for file in (target / 'two-series').glob('*.dcm'):
    shutil.copyfile(file, rail / file.name)
for series in range(3, 21):
    for instance in range(1, 4):
        image = pydicom.dcmread(io.BytesIO(fixtures.image_bytes(instance=instance)))
        image.SeriesInstanceUID += f'.{series}'
        image.SOPInstanceUID += f'.{series}'
        image.file_meta.MediaStorageSOPInstanceUID = image.SOPInstanceUID
        image.SeriesNumber = series
        image.SeriesDescription = f'Synthetic rail series {series} with a long descriptive name'
        if series == 3:
            image.SliceThickness = 0.5 if instance % 2 else 1.5
        elif series == 20:
            del image.SliceThickness
        image.save_as(rail / f'rail-{series:02d}-{instance}.dcm')
print('Synthetic fixtures created')
