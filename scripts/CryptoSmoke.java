import java.security.KeyPair;
import java.security.KeyPairGenerator;
import java.security.Signature;

/** Smoke test for the EC provider in Netfly's compact jlink runtime. */
public final class CryptoSmoke {
    public static void main(String[] args) throws Exception {
        KeyPairGenerator generator = KeyPairGenerator.getInstance("EC");
        generator.initialize(256);
        KeyPair pair = generator.generateKeyPair();

        byte[] payload = "netfly-jvm-smoke".getBytes(java.nio.charset.StandardCharsets.UTF_8);
        Signature signer = Signature.getInstance("SHA256withECDSA");
        signer.initSign(pair.getPrivate());
        signer.update(payload);
        byte[] signature = signer.sign();

        signer.initVerify(pair.getPublic());
        signer.update(payload);
        if (!signer.verify(signature)) {
            throw new IllegalStateException("ECDSA verification failed");
        }
        System.out.println("EC crypto provider OK");
    }
}
