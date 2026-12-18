# Bench sandbox: replay rosbags, run sims, make plots and Foxglove layouts.
#   docker build -t kyber/bench-sandbox:lyrical bots/sandbox/images/bench
# ROS 2 Lyrical Luth is the newest LTS (May 2026, supported to May 2031, Ubuntu 26.04).
# Change ROS_DISTRO to build another distro.
ARG ROS_DISTRO=lyrical
FROM ros:${ROS_DISTRO}-ros-base
ARG ROS_DISTRO
RUN apt-get update && apt-get install -y --no-install-recommends \
      ros-${ROS_DISTRO}-rosbag2-storage-mcap \
      ros-${ROS_DISTRO}-foxglove-bridge \
      python3-numpy python3-scipy python3-pandas python3-matplotlib python3-yaml \
      git jq less build-essential cmake python3-colcon-common-extensions python3-pytest \
    && rm -rf /var/lib/apt/lists/*
# /repos is mounted read-only; git needs to trust it to clone from it.
RUN git config --system --add safe.directory '*'
# Every shell the bot opens has ROS sourced.
RUN echo "source /opt/ros/${ROS_DISTRO}/setup.bash" >> /etc/bash.bashrc
ENV MPLBACKEND=Agg
WORKDIR /workspace
