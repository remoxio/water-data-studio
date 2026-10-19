#!/usr/bin/env bash
# Creates the database test VM on the local libvirt host (qemu:///system):
# Ubuntu 24.04 with Docker, a fixed IP on the `default` NAT network and SSH
# access for user `wds`. Exits without changes if the VM already exists.
#
# Remove it again with:
#   virsh -c qemu:///system destroy wds-dbtest
#   virsh -c qemu:///system undefine wds-dbtest --remove-all-storage
#   virsh -c qemu:///system net-update default delete ip-dhcp-host \
#     "<host mac='52:54:00:57:d5:01'/>" --live --config
set -euo pipefail

NAME=${WDS_VM_NAME:-wds-dbtest}
POOL=${WDS_VM_POOL:-vmfast}
CPUS=${WDS_VM_CPUS:-8}
MEMORY_MB=${WDS_VM_MEMORY_MB:-32768}
DISK_GB=${WDS_VM_DISK_GB:-200}
NETWORK=${WDS_VM_NETWORK:-default}
MAC=${WDS_VM_MAC:-52:54:00:57:d5:01}
IP=${WDS_VM_IP:-192.168.122.60}
SSH_KEY=${WDS_VM_SSH_KEY:-$HOME/.ssh/id_ed25519.pub}
IMAGE_BASE=https://cloud-images.ubuntu.com/noble/current
IMAGE=noble-server-cloudimg-amd64.img
CACHE=${XDG_CACHE_HOME:-$HOME/.cache}/wds

export LIBVIRT_DEFAULT_URI=qemu:///system

if virsh dominfo "$NAME" &>/dev/null; then
  echo "VM $NAME already exists"
  exit 0
fi
[[ -f $SSH_KEY ]] || { echo "SSH public key not found: $SSH_KEY" >&2; exit 1; }

# Base image, cached and verified against Ubuntu's published checksums.
mkdir -p "$CACHE"
if [[ ! -f $CACHE/$IMAGE ]]; then
  curl -fL -o "$CACHE/$IMAGE.part" "$IMAGE_BASE/$IMAGE"
  curl -fsSL "$IMAGE_BASE/SHA256SUMS" | grep " \*\?$IMAGE\$" | sed "s#$IMAGE\$#$IMAGE.part#" \
    | (cd "$CACHE" && sha256sum -c -)
  mv "$CACHE/$IMAGE.part" "$CACHE/$IMAGE"
fi

# Disk: libvirt copies the image into the pool (no root needed), then grows
# it. cloud-init expands the root filesystem on first boot.
vol=$NAME.qcow2
virsh vol-create-as "$POOL" "$vol" 4G --format qcow2
virsh vol-upload --pool "$POOL" "$vol" "$CACHE/$IMAGE"
virsh pool-refresh "$POOL" >/dev/null
virsh vol-resize --pool "$POOL" "$vol" "${DISK_GB}G"

# Fixed address, so connection URLs never change.
virsh net-update "$NETWORK" add-last ip-dhcp-host \
  "<host mac='$MAC' name='$NAME' ip='$IP'/>" --live --config

user_data=$(mktemp)
trap 'rm -f "$user_data"' EXIT
cat >"$user_data" <<EOF
#cloud-config
hostname: $NAME
users:
  - name: wds
    groups: [sudo]
    shell: /bin/bash
    sudo: "ALL=(ALL) NOPASSWD:ALL"
    ssh_authorized_keys:
      - $(cat "$SSH_KEY")
package_update: true
package_upgrade: true
packages: [docker.io, docker-compose-v2, docker-buildx, qemu-guest-agent, rsync]
write_files:
  # Cassandra and Elasticsearch-style servers want many memory maps.
  - path: /etc/sysctl.d/90-databases.conf
    content: |
      vm.max_map_count = 262144
runcmd:
  - [usermod, -aG, docker, wds]
  - [sysctl, --system]
  - [systemctl, enable, --now, docker, qemu-guest-agent]
EOF

virt-install \
  --name "$NAME" \
  --memory "$MEMORY_MB" \
  --vcpus "$CPUS" \
  --cpu host-passthrough \
  --osinfo ubuntu24.04 \
  --import \
  --disk "vol=$POOL/$vol,bus=virtio" \
  --network "network=$NETWORK,mac=$MAC,model=virtio" \
  --cloud-init "user-data=$user_data" \
  --graphics none \
  --noautoconsole

echo "Waiting for $NAME ($IP) to finish cloud-init..."
for _ in $(seq 1 90); do
  # Exit code 2 means "done, with recoverable errors" (e.g. deprecation warnings).
  if ssh -o StrictHostKeyChecking=accept-new -o ConnectTimeout=3 -o BatchMode=yes \
    "wds@$IP" 'cloud-init status --wait >/dev/null || [ $? -eq 2 ]' 2>/dev/null; then
    # A multiplexed SSH master opened during cloud-init would keep serving
    # sessions without the docker group, which cloud-init adds at the end.
    ssh -O exit "wds@$IP" 2>/dev/null || true
    echo "Ready: ssh wds@$IP"
    exit 0
  fi
  sleep 5
done
echo "Timed out; check with: virsh console $NAME" >&2
exit 1
