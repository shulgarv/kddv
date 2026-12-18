"""Create synthetic browser regression inputs, without copying patient data."""
import importlib.util
import io
import struct
import shutil
import pydicom
from pathlib import Path
import sys

root = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(root))
spec = importlib.util.spec_from_file_location('fixtures', root / 'test-local-metadata.py')
assert spec and spec.loader
fixtures = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fixtures)
target = Path(sys.argv[1])
for name in ('directory', 'charset', 'mixed', 'invalid', 'directory-only', 'mpr', 'mpr-slab',
            'mpr-superior', 'mpr-inferior', 'two-series', 'two-dates', 'two-dates-grid', 'service-series'):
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
        study.file_meta.MediaStorageSOPInstanceUID = sop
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
            grid.file_meta.MediaStorageSOPInstanceUID = sop
            value = base + 10 * instance
            grid.PixelData = struct.pack('<4096H', *([value] * 4096))
            grid.save_as(target / 'two-dates-grid' / f'{study_name}-{tag}-{instance:02d}.dcm')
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
