package storage

import (
	"bytes"
	"context"
	"fmt"
	"io"
	"log/slog"
	"path"
	"strings"

	"github.com/aws/aws-sdk-go-v2/aws"
	"github.com/aws/aws-sdk-go-v2/config"
	"github.com/aws/aws-sdk-go-v2/credentials"
	"github.com/aws/aws-sdk-go-v2/service/s3"
	"github.com/aws/aws-sdk-go-v2/service/s3/types"
)

type S3Config struct {
	Endpoint     string `toml:"endpoint" json:"endpoint"`
	Region       string `toml:"region" json:"region"`
	Bucket       string `toml:"bucket" json:"bucket"`
	AccessKey    string `toml:"access_key" json:"access_key"`
	SecretKey    string `toml:"secret_key" json:"secret_key"`
	PathPrefix   string `toml:"path_prefix" json:"path_prefix"`
	UsePathStyle bool   `toml:"use_path_style" json:"use_path_style"`
}

type S3Storage struct {
	client     *s3.Client
	bucket     string
	pathPrefix string
}

func NewS3Storage(cfg S3Config) (*S3Storage, error) {
	if cfg.Bucket == "" {
		return nil, fmt.Errorf("s3 bucket is required")
	}
	if cfg.Region == "" {
		cfg.Region = "us-east-1"
	}

	var opts []func(*config.LoadOptions) error
	opts = append(opts, config.WithRegion(cfg.Region))

	if cfg.AccessKey != "" && cfg.SecretKey != "" {
		opts = append(opts, config.WithCredentialsProvider(credentials.NewStaticCredentialsProvider(
			cfg.AccessKey, cfg.SecretKey, "",
		)))
	}

	ctx := context.Background()
	awsCfg, err := config.LoadDefaultConfig(ctx, opts...)
	if err != nil {
		return nil, fmt.Errorf("failed to load AWS config: %w", err)
	}

	clientOpts := []func(*s3.Options){}
	if cfg.Endpoint != "" {
		clientOpts = append(clientOpts, func(o *s3.Options) {
			o.BaseEndpoint = aws.String(cfg.Endpoint)
			if cfg.UsePathStyle {
				o.UsePathStyle = true
			}
		})
	}

	client := s3.NewFromConfig(awsCfg, clientOpts...)

	return &S3Storage{
		client:     client,
		bucket:     cfg.Bucket,
		pathPrefix: strings.Trim(cfg.PathPrefix, "/"),
	}, nil
}

func (s *S3Storage) s3Key(vaultID, filePath string) string {
	if s.pathPrefix != "" {
		return fmt.Sprintf("%s/%s/%s", s.pathPrefix, vaultID, filePath)
	}
	return fmt.Sprintf("%s/%s", vaultID, filePath)
}

func (s *S3Storage) Write(vaultID, path string, data []byte) error {
	key := s.s3Key(vaultID, path)

	if len(data) > 5*1024*1024 {
		return s.multipartUpload(key, data)
	}

	_, err := s.client.PutObject(context.Background(), &s3.PutObjectInput{
		Bucket: aws.String(s.bucket),
		Key:    aws.String(key),
		Body:   bytes.NewReader(data),
	})
	if err != nil {
		return fmt.Errorf("s3 put object failed: %w", err)
	}
	return nil
}

func (s *S3Storage) multipartUpload(key string, data []byte) error {
	ctx := context.Background()
	partSize := int64(5 * 1024 * 1024)

	createOut, err := s.client.CreateMultipartUpload(ctx, &s3.CreateMultipartUploadInput{
		Bucket: aws.String(s.bucket),
		Key:    aws.String(key),
	})
	if err != nil {
		return fmt.Errorf("s3 create multipart upload failed: %w", err)
	}

	var parts []types.CompletedPart
	var partNumber int32 = 1

	reader := bytes.NewReader(data)
	for {
		chunk := make([]byte, partSize)
		n, err := reader.Read(chunk)
		if err != nil && err != io.EOF {
			_, _ = s.client.AbortMultipartUpload(ctx, &s3.AbortMultipartUploadInput{
				Bucket:   aws.String(s.bucket),
				Key:      aws.String(key),
				UploadId: createOut.UploadId,
			})
			return fmt.Errorf("s3 multipart read failed: %w", err)
		}
		if n == 0 {
			break
		}

		uploadOut, err := s.client.UploadPart(ctx, &s3.UploadPartInput{
			Bucket:     aws.String(s.bucket),
			Key:        aws.String(key),
			UploadId:   createOut.UploadId,
			PartNumber: aws.Int32(partNumber),
			Body:       bytes.NewReader(chunk[:n]),
		})
		if err != nil {
			_, _ = s.client.AbortMultipartUpload(ctx, &s3.AbortMultipartUploadInput{
				Bucket:   aws.String(s.bucket),
				Key:      aws.String(key),
				UploadId: createOut.UploadId,
			})
			return fmt.Errorf("s3 upload part %d failed: %w", partNumber, err)
		}

		parts = append(parts, types.CompletedPart{
			ETag:       uploadOut.ETag,
			PartNumber: aws.Int32(partNumber),
		})
		partNumber++
	}

	_, err = s.client.CompleteMultipartUpload(ctx, &s3.CompleteMultipartUploadInput{
		Bucket:   aws.String(s.bucket),
		Key:      aws.String(key),
		UploadId: createOut.UploadId,
		MultipartUpload: &types.CompletedMultipartUpload{
			Parts: parts,
		},
	})
	if err != nil {
		return fmt.Errorf("s3 complete multipart upload failed: %w", err)
	}

	slog.Info("s3 multipart upload complete", "key", key, "parts", len(parts))
	return nil
}

func (s *S3Storage) Read(vaultID, path string) ([]byte, error) {
	key := s.s3Key(vaultID, path)

	out, err := s.client.GetObject(context.Background(), &s3.GetObjectInput{
		Bucket: aws.String(s.bucket),
		Key:    aws.String(key),
	})
	if err != nil {
		return nil, fmt.Errorf("s3 get object failed: %w", err)
	}
	defer out.Body.Close()

	data, err := io.ReadAll(out.Body)
	if err != nil {
		return nil, fmt.Errorf("s3 read object failed: %w", err)
	}
	return data, nil
}

func (s *S3Storage) Delete(vaultID, path string) error {
	key := s.s3Key(vaultID, path)

	_, err := s.client.DeleteObject(context.Background(), &s3.DeleteObjectInput{
		Bucket: aws.String(s.bucket),
		Key:    aws.String(key),
	})
	if err != nil {
		return fmt.Errorf("s3 delete object failed: %w", err)
	}
	return nil
}

func (s *S3Storage) Rename(vaultID, oldPath, newPath string) error {
	oldKey := s.s3Key(vaultID, oldPath)
	newKey := s.s3Key(vaultID, newPath)

	_, err := s.client.CopyObject(context.Background(), &s3.CopyObjectInput{
		Bucket:     aws.String(s.bucket),
		Key:        aws.String(newKey),
		CopySource: aws.String(fmt.Sprintf("%s/%s", s.bucket, oldKey)),
	})
	if err != nil {
		return fmt.Errorf("s3 copy object failed: %w", err)
	}

	_, err = s.client.DeleteObject(context.Background(), &s3.DeleteObjectInput{
		Bucket: aws.String(s.bucket),
		Key:    aws.String(oldKey),
	})
	if err != nil {
		slog.Warn("s3 rename: failed to delete old key", "key", oldKey, "error", err)
	}

	return nil
}

func (s *S3Storage) Exists(vaultID, path string) bool {
	key := s.s3Key(vaultID, path)
	_, err := s.client.HeadObject(context.Background(), &s3.HeadObjectInput{
		Bucket: aws.String(s.bucket),
		Key:    aws.String(key),
	})
	return err == nil
}

func (s *S3Storage) HealthCheck() error {
	ctx := context.Background()
	_, err := s.client.HeadBucket(ctx, &s3.HeadBucketInput{
		Bucket: aws.String(s.bucket),
	})
	if err != nil {
		return fmt.Errorf("s3 bucket %s not accessible: %w", s.bucket, err)
	}
	return nil
}

func (s *S3Storage) WalkFiles(vaultID string, fn func(relPath string, reader io.Reader) error) error {
	ctx := context.Background()
	// s3Key(vaultID, "") already yields a trailing-slash prefix (e.g. "v1/" or
	// "prefix/v1/"); do not append another slash or the List prefix won't match.
	prefix := s.s3Key(vaultID, "")

	paginator := s3.NewListObjectsV2Paginator(s.client, &s3.ListObjectsV2Input{
		Bucket: aws.String(s.bucket),
		Prefix: aws.String(prefix),
	})

	for paginator.HasMorePages() {
		page, err := paginator.NextPage(ctx)
		if err != nil {
			return fmt.Errorf("s3 list objects failed: %w", err)
		}

		for _, obj := range page.Contents {
			relPath := strings.TrimPrefix(*obj.Key, prefix)
			if relPath == "" {
				continue
			}

			out, err := s.client.GetObject(ctx, &s3.GetObjectInput{
				Bucket: aws.String(s.bucket),
				Key:    obj.Key,
			})
			if err != nil {
				slog.Warn("s3 walk: failed to get object", "key", *obj.Key, "error", err)
				continue
			}

			err = fn(relPath, out.Body)
			out.Body.Close()
			if err != nil {
				return err
			}
		}
	}

	return nil
}

func ValidateS3Key(filePath string) error {
	if strings.Contains(filePath, "..") {
		return fmt.Errorf("path traversal detected: %s", filePath)
	}
	if path.IsAbs(filePath) {
		return fmt.Errorf("absolute path not allowed: %s", filePath)
	}
	return nil
}
