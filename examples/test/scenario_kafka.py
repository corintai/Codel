"""Start one disposable Kafka broker with loopback-only access."""
import socket
import subprocess
import time

if __package__:
    from .resources import container
else:
    from resources import container


def kafka_broker(stack, topic="risk"):
    # Kafka needs the mapped port in its advertised listener at startup.
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", 0))
        addr = f"127.0.0.1:{listener.getsockname()[1]}"
    cid, _ = container(stack, "apache/kafka:4.0.2", 9092, {
        "KAFKA_NODE_ID": "1",
        "KAFKA_PROCESS_ROLES": "broker,controller",
        "KAFKA_LISTENERS": "PLAINTEXT://:9092,CONTROLLER://:9093,INTERNAL://:29092",
        "KAFKA_ADVERTISED_LISTENERS": f"PLAINTEXT://{addr},INTERNAL://localhost:29092",
        "KAFKA_LISTENER_SECURITY_PROTOCOL_MAP": "PLAINTEXT:PLAINTEXT,CONTROLLER:PLAINTEXT,INTERNAL:PLAINTEXT",
        "KAFKA_CONTROLLER_QUORUM_VOTERS": "1@localhost:9093",
        "KAFKA_CONTROLLER_LISTENER_NAMES": "CONTROLLER",
        "KAFKA_INTER_BROKER_LISTENER_NAME": "INTERNAL",
        "KAFKA_OFFSETS_TOPIC_REPLICATION_FACTOR": "1",
        "KAFKA_GROUP_INITIAL_REBALANCE_DELAY_MS": "0",
    }, addr.split(":")[1])

    def kafka(command, *args):
        command = ["docker", "exec", cid, f"/opt/kafka/bin/kafka-{command}.sh",
                   "--bootstrap-server", "localhost:29092", *args]
        return subprocess.check_output(command, text=True, stderr=subprocess.PIPE, timeout=40).strip()

    for _ in range(60):
        try:
            kafka("topics", "--list")
            break
        except subprocess.CalledProcessError:
            time.sleep(1)
    else:
        raise TimeoutError("Kafka startup")
    kafka("topics", "--create", "--topic", topic, "--partitions", "1", "--replication-factor", "1")
    return addr, kafka
