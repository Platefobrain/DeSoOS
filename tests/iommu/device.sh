# Sourced by the tests that start QEMU with an IOMMU: IOMMU_DEV, the -device argument of QEMU's AMD-Vi.
# QEMU 10.2 and newer translate the DMA of a device only with dma-remap=on – without it every
# transfer passes, whatever the tables say.  Older ones always translate and do not know the option.
IOMMU_DEV="amd-iommu,intremap=off"
if qemu-system-x86_64 -device amd-iommu,help 2>/dev/null | grep '^ *dma-remap=' > /dev/null; then
  IOMMU_DEV="$IOMMU_DEV,dma-remap=on"
fi
