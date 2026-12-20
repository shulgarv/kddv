# pyright: reportAttributeAccessIssue=false, reportArgumentType=false
# pydicom 3.0 stubs are stricter than pydicom at runtime: UID attributes are
# typed as `UID`, not `str`, and FileDataset(None, ...) is rejected although it
# is the documented way to build an empty dataset. These synthetic fixtures
# construct metadata on purpose, so the stub pedantry is turned off here only.
"""Synthetic DICOM payloads for the KDDV verification suite."""
import struct
from io import BytesIO

from pydicom.dataset import Dataset, FileDataset, FileMetaDataset
from pydicom.sequence import Sequence


def image_bytes(charsets: str | list[str] = 'ISO_IR 100', instance: int = 1):
    meta = FileMetaDataset()
    meta.MediaStorageSOPClassUID = '1.2.840.10008.5.1.4.1.1.2'
    meta.MediaStorageSOPInstanceUID = f'1.2.826.0.1.3680043.10.543.9.1.{instance}'
    meta.TransferSyntaxUID = '1.2.840.10008.1.2.1'
    ds = FileDataset(None, {}, file_meta=meta, preamble=b'\0' * 128)
    ds.SOPClassUID = meta.MediaStorageSOPClassUID
    ds.SOPInstanceUID = meta.MediaStorageSOPInstanceUID
    ds.StudyInstanceUID = '1.2.826.0.1.3680043.10.543.9'
    ds.SeriesInstanceUID = '1.2.826.0.1.3680043.10.543.9.1'
    ds.FrameOfReferenceUID = '1.2.826.0.1.3680043.10.543.9.2'
    ds.SpecificCharacterSet = charsets
    multi = isinstance(charsets, list)
    ds.PatientName = 'TEST^ПРИМЕР' if multi else 'TEST^LATIN'
    ds.PatientID = 'SYNTHETIC-ONLY'
    ds.StudyDate = '20261009'
    ds.StudyTime = '120000'
    ds.Modality = 'CT'
    ds.SeriesDescription = 'Тестовая серия' if multi else 'Synthetic CT'
    ds.SeriesNumber = 1
    ds.InstanceNumber = instance
    ds.ImageType = ['ORIGINAL', 'PRIMARY', 'AXIAL']
    ds.ImagePositionPatient = [0, 0, instance]
    ds.ImageOrientationPatient = [1, 0, 0, 0, 1, 0]
    ds.PixelSpacing = [1, 1]
    ds.SliceThickness = 1
    ds.Rows = 64
    ds.Columns = 64
    ds.SamplesPerPixel = 1
    ds.PhotometricInterpretation = 'MONOCHROME2'
    ds.BitsAllocated = 16
    ds.BitsStored = 16
    ds.HighBit = 15
    ds.PixelRepresentation = 0
    ds.RescaleIntercept = -1024
    ds.RescaleSlope = 1
    ds.WindowCenter = 40
    ds.WindowWidth = 400
    pixels = [1524 if (x-32)**2+(y-32)**2 < 64 else 1064 if (x-32)**2+(y-32)**2 < 576 else 24
              for y in range(64) for x in range(64)]
    ds.PixelData = struct.pack('<4096H', *pixels)
    if multi:
        item = Dataset()
        item.SpecificCharacterSet = charsets
        item.RequestedProcedureDescription = 'Тест вложенного текста'
        ds.RequestAttributesSequence = Sequence([item])
    stream = BytesIO()
    ds.save_as(stream, enforce_file_format=True)
    return stream.getvalue()


def directory_bytes():
    meta = FileMetaDataset()
    meta.MediaStorageSOPClassUID = '1.2.840.10008.1.3.10'
    meta.MediaStorageSOPInstanceUID = '1.2.826.0.1.3680043.10.543.9.99'
    meta.TransferSyntaxUID = '1.2.840.10008.1.2.1'
    ds = FileDataset(None, {}, file_meta=meta, preamble=b'\0' * 128)
    ds.FileSetID = 'SYNTHETIC'
    ds.OffsetOfTheFirstDirectoryRecordOfTheRootDirectoryEntity = 0
    ds.OffsetOfTheLastDirectoryRecordOfTheRootDirectoryEntity = 0
    ds.FileSetConsistencyFlag = 0
    ds.DirectoryRecordSequence = []
    stream = BytesIO()
    ds.save_as(stream, enforce_file_format=True)
    return stream.getvalue()
